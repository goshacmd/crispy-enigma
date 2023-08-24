//! VirtIO block device driver
//! See:
//! https://docs.oasis-open.org/virtio/virtio/v1.1/virtio-v1.1.html
//! https://web.eecs.utk.edu/~smarz1/courses/cosc361/notes/virtio/
//! https://osblog.stephenmarz.com/ch9.html
//! https://github.com/rcore-os/virtio-drivers/blob/master/src/transport/mmio.rs

use bit_field::BitField;
use core::marker::PhantomData;
use core::mem::size_of;
use core::ptr::NonNull;
use num_traits::{PrimInt, Unsigned};

use crate::memory::{phys, PhysicalAddress, PAGE_SIZE};
use crate::platform::QemuVirtMachine::resolve_mmio_addr;

/// Allows to get `MmioPtr<S>` from `MmioPtr<T>` using `t.s` syntax
macro_rules! map_field {
    ($vol:ident.$place:ident) => {{
        $vol.map(|ptr| unsafe { core::ptr::addr_of_mut!((*ptr).$place) })
    }};
}

const SECTOR_SIZE: usize = 512;

const VIRTIO_MAGIC: u32 = 0x74_72_69_76; // "triv" ("virt" in little-endian)
const VIRTIO_VERSION: u32 = 2;
const VIRTIO_VENDOR: u32 = 0x554d4551;
const VIRTIO_BLK_DEV_ID: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceDiscoveryError {
    MagicMismatch,
    VersionMismatch,
    DeviceIdMismatch,
    VendorIdMismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QueueInitError {
    Queue0InUse,
    Queue0Absent,
    MaxQueueTooShort,
    QueueSizeNotPowerOfTwo(usize),
    AllocationError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceInitError {
    Discovery(DeviceDiscoveryError),
    FeatureNegotiation,
    Queue(QueueInitError),
}

const QUEUE_SIZE: usize = 8; // must be a power of two

pub struct VirtIOBlk {
    transport: VirtIOBlkMMIOTransport,
    queue: VirtIOBlkQueue,
    capacity_kb: u64,
}
impl VirtIOBlk {
    pub fn init(base_addr: PhysicalAddress) -> Result<Self, DeviceInitError> {
        let mut transport = VirtIOBlkMMIOTransport::new(MmioPtr(base_addr, PhantomData))
            .map_err(|err| DeviceInitError::Discovery(err))?;

        let mut disable_features = BlockFeatures::empty();
        disable_features.set(FeatureBit::RO, true);
        disable_features.set(FeatureBit::SCSI, true);
        disable_features.set(FeatureBit::CONFIG_WCE, true);
        disable_features.set(FeatureBit::MQ, true);
        disable_features.set(FeatureBit::ANY_LAYOUT, true);
        disable_features.set(FeatureBit::RING_EVENT_IDX, true);
        disable_features.set(FeatureBit::RING_INDIRECT_DESC, true);

        transport
            .begin_init(disable_features)
            .map_err(|_| DeviceInitError::FeatureNegotiation)?;

        let queue = VirtIOBlkQueue::new(&mut transport)
            .map_err(|err| return DeviceInitError::Queue(err))?;

        transport.finish_init();

        let capacity_kb = transport.capacity_kb();

        Ok(VirtIOBlk {
            transport,
            queue,
            capacity_kb,
        })
    }

    pub fn capacity_kb(&self) -> u64 {
        self.capacity_kb
    }

    // pub fn read_block(&mut self, sector_id: usize, buf: &[u8]) -> ReadResultToken {
    //     assert!(buf.len() > 0);
    //     assert!(buf.len() % SECTOR_SIZE == 0);
    // }

    pub fn handle_interrupt(&self) {
        panic!("cannot handle virtio block interrupt");
        // TODO
    }
}

struct ReadResultToken(u64);

struct VirtIOBlkQueue {
    // pointer to array of descriptors. must be page size aligned
    desc: NonNull<[QueueDescriptior]>,
    // pointer to available ring. must be page size aligned
    avail: NonNull<AvailRing>,
    // pointer to used ring. must be page size aligned
    used: NonNull<UsedRing>,
    // keeps track of whether a given ID is free
    free_count: usize,
    free: [bool; QUEUE_SIZE],
}
impl VirtIOBlkQueue {
    fn new(transport: &mut VirtIOBlkMMIOTransport) -> Result<Self, QueueInitError> {
        let header = transport.header;

        // initialize queue 0
        map_field!(header.queue_sel).write(0);
        // ensure queue 0 is not in use
        if map_field!(header.queue_ready).read() != 0 {
            return Err(QueueInitError::Queue0InUse);
        }

        // check max queue size
        let queue_num_max = map_field!(header.queue_num_max).read();
        if queue_num_max == 0 {
            return Err(QueueInitError::Queue0Absent);
        }
        if queue_num_max < QUEUE_SIZE as u32 {
            return Err(QueueInitError::MaxQueueTooShort);
        }
        if !QUEUE_SIZE.is_power_of_two() {
            return Err(QueueInitError::QueueSizeNotPowerOfTwo(QUEUE_SIZE));
        }

        let (desc_bytes, avail_bytes, used_bytes) = Self::queue_struct_sizes();

        // TODO: more optimal use of space instead of allocating entire pages for relatively small structures?

        let desc_pages = pages_to_fit(desc_bytes);
        let avail_pages = pages_to_fit(avail_bytes);
        let used_pages = pages_to_fit(used_bytes);

        let desc_block =
            phys::zalloc_block(desc_pages).map_err(|_| QueueInitError::AllocationError)?;
        let avail_block =
            phys::zalloc_block(avail_pages).map_err(|_| QueueInitError::AllocationError)?;
        let used_block =
            phys::zalloc_block(used_pages).map_err(|_| QueueInitError::AllocationError)?;

        let desc_ptr = desc_block
            .addr()
            .as_byte_ptr_mut()
            .cast::<QueueDescriptior>();
        let desc_slice_ptr = core::ptr::slice_from_raw_parts_mut(desc_ptr, QUEUE_SIZE);
        let avail_ptr = avail_block.addr().as_byte_ptr_mut().cast::<AvailRing>();
        let used_ptr = used_block.addr().as_byte_ptr_mut().cast::<UsedRing>();

        let (desc_low, desc_high) = u64_to_low_high(desc_ptr as u64);
        let (avail_low, avail_high) = u64_to_low_high(avail_ptr as u64);
        let (used_low, used_high) = u64_to_low_high(used_ptr as u64);

        map_field!(header.queue_desc_low).write(desc_low);
        map_field!(header.queue_desc_high).write(desc_high);
        map_field!(header.queue_driver_low).write(avail_low);
        map_field!(header.queue_driver_high).write(avail_high);
        map_field!(header.queue_device_low).write(used_low);
        map_field!(header.queue_device_high).write(used_high);

        map_field!(header.queue_num).write(QUEUE_SIZE as u32);
        map_field!(header.queue_ready).write(1);

        // TODO

        Ok(VirtIOBlkQueue {
            desc: NonNull::new(desc_slice_ptr).unwrap(),
            avail: NonNull::new(avail_ptr).unwrap(),
            used: NonNull::new(used_ptr).unwrap(),
            free_count: QUEUE_SIZE,
            free: [true; QUEUE_SIZE],
        })
    }

    /// Returns byte sizes of `descriptors, available ring, used ring`
    fn queue_struct_sizes() -> (usize, usize, usize) {
        let desc = size_of::<QueueDescriptior>() * QUEUE_SIZE;
        let avail = size_of::<AvailRing>() * QUEUE_SIZE;
        let used = size_of::<UsedRing>() * QUEUE_SIZE;
        (desc, avail, used)
    }

    fn free_desc_idx(&mut self, idx: DescrIdx) {
        if self.free[idx.0 as usize] == false {
            self.free_count += 1;
            self.free[idx.0 as usize] = true;
        }
    }

    fn alloc_desc_idx(&mut self) -> Option<DescrIdx> {
        for (idx, is_free) in self.free.iter_mut().enumerate() {
            if *is_free {
                *is_free = false;
                self.free_count -= 1;
                return Some(DescrIdx(idx as u16));
            }
        }
        None
    }

    fn alloc_3_desc_idx(&mut self) -> Option<(DescrIdx, DescrIdx, DescrIdx)> {
        if self.free_count < 3 {
            return None;
        }

        let idx1 = self.alloc_desc_idx().unwrap();
        let idx2 = self.alloc_desc_idx().unwrap();
        let idx3 = self.alloc_desc_idx().unwrap();

        Some((idx1, idx2, idx3))
    }
}

fn pages_to_fit(bytes: usize) -> usize {
    bytes / PAGE_SIZE + {
        if bytes % PAGE_SIZE == 0 {
            0
        } else {
            1
        }
    }
}

fn u64_to_low_high(num: u64) -> (u32, u32) {
    let low = num as u32;
    let high = (num >> 32) as u32;
    (low, high)
}

struct VirtIOBlkMMIOTransport {
    header: MmioPtr<VirtIOHeader>,
}
impl VirtIOBlkMMIOTransport {
    fn new(header: MmioPtr<VirtIOHeader>) -> Result<Self, DeviceDiscoveryError> {
        if map_field!(header.magic).read() != VIRTIO_MAGIC {
            return Err(DeviceDiscoveryError::MagicMismatch);
        }

        if map_field!(header.version).read() != VIRTIO_VERSION {
            return Err(DeviceDiscoveryError::VersionMismatch);
        }

        if map_field!(header.device_id).read() != VIRTIO_BLK_DEV_ID {
            return Err(DeviceDiscoveryError::DeviceIdMismatch);
        }

        if map_field!(header.vendor_id).read() != VIRTIO_VENDOR {
            return Err(DeviceDiscoveryError::VendorIdMismatch);
        }

        Ok(VirtIOBlkMMIOTransport { header })
    }

    #[inline]
    /// Returns Err() if feature negotiation failed
    fn begin_init(&mut self, disable_features: BlockFeatures) -> Result<(), ()> {
        let header = self.header;

        let mut status_reg = map_field!(header.status);

        // reset
        let mut status = DeviceStatus::reset();
        status_reg.write(status);
        // acknowledge status bit
        status.set(DeviceStatusBit::ACKNOWLEDGE, true);
        status_reg.write(status);
        // driver status bit
        status.set(DeviceStatusBit::DRIVER, true);
        status_reg.write(status);

        // negotiate features
        let mut features = map_field!(header.device_features).read();
        features.disable(disable_features);
        map_field!(header.driver_features).write(features);

        // tell the device that feature negotiation is complete
        status.set(DeviceStatusBit::FEATURES_OK, true);
        status_reg.write(status);

        // re-read status to make sure that FEATURES_OK is still set
        if !status_reg.read().has(DeviceStatusBit::FEATURES_OK) {
            return Err(());
        }

        map_field!(header.legacy_guest_page_size).write(PAGE_SIZE as u32);

        Ok(())
    }

    #[inline]
    fn finish_init(&mut self) {
        let header = self.header;

        let mut status_reg = map_field!(header.status);
        let mut status = status_reg.read();
        status.set(DeviceStatusBit::DRIVER_OK, true);
        status_reg.write(status);
    }

    #[inline]
    fn config(&mut self) -> MmioPtr<BlkConfig> {
        let header = self.header;
        map_field!(header.config)
    }

    #[inline]
    fn capacity_kb(&mut self) -> u64 {
        let config = self.config();
        let capacity_sectors = map_field!(config.capacity).read() as u64;
        capacity_sectors * (SECTOR_SIZE as u64) / 1024
    }
}

#[repr(C)]
struct VirtIOHeader {
    magic: ReadOnly<u32>,
    version: ReadOnly<u32>,
    device_id: ReadOnly<u32>,
    vendor_id: ReadOnly<u32>,
    device_features: ReadOnly<BlockFeatures>,
    device_features_sel: WriteOnly<u32>,
    __reserved1: [u32; 2],
    driver_features: WriteOnly<BlockFeatures>,
    driver_features_sel: WriteOnly<u32>,
    legacy_guest_page_size: WriteOnly<u32>,
    __reserved2: u32,
    queue_sel: WriteOnly<u32>,
    queue_num_max: ReadOnly<u32>,
    queue_num: WriteOnly<u32>,
    legacy_queue_align: WriteOnly<u32>,
    legacy_queue_pfn: ReadWrite<u32>,
    queue_ready: ReadWrite<u32>,
    __reserved3: [u32; 2],
    queue_notify: WriteOnly<u32>,
    __reserved4: [u32; 3],
    interrupt_status: ReadOnly<u32>,
    interrupt_ack: WriteOnly<u32>,
    __reserved5: [u32; 2],
    status: ReadWrite<DeviceStatus>,
    __reserved6: [u32; 3],
    queue_desc_low: WriteOnly<u32>,
    queue_desc_high: WriteOnly<u32>,
    __reserved7: [u32; 2],
    queue_driver_low: WriteOnly<u32>,
    queue_driver_high: WriteOnly<u32>,
    __reserved8: [u32; 2],
    queue_device_low: WriteOnly<u32>,
    queue_device_high: WriteOnly<u32>,
    __reserved9: [u32; 21],
    config_generation: ReadOnly<u32>,
    config: BlkConfig,
}

#[repr(C)]
struct BlkConfig {
    capacity: ReadOnly<u64>,
    size_max: ReadOnly<u32>,
    seg_max: ReadOnly<u32>,
    cylinders: ReadOnly<u16>,
    heads: ReadOnly<u8>,
    sectors: ReadOnly<u8>,
    blk_size: ReadOnly<u32>,
    physical_block_exp: ReadOnly<u8>,
    alignment_offset: ReadOnly<u8>,
    min_io_size: ReadOnly<u16>,
    opt_io_size: ReadOnly<u32>,
    writeback: ReadOnly<u8>,
    __reserved1: [u8; 3],
    max_discard_sectors: ReadOnly<u32>,
    max_discard_seg: ReadOnly<u32>,
    discard_sector_alignment: ReadOnly<u32>,
    max_write_zeroes_sectors: ReadOnly<u32>,
    max_write_zeroes_seg: ReadOnly<u32>,
    write_zeroes_may_unmap: ReadOnly<u8>,
    __reserved2: [u8; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum DeviceStatusBit {
    /// Indicates that the OS found the device and recognized it as a valid virtio device
    ACKNOWLEDGE = 0,
    /// Indicates that the OS knows how to drive the device
    DRIVER = 1,
    /// Indicates that something went wrong and the OS gave up on the device
    FAILED = 7,
    /// Indicates that the driver has acknowledged all features and feature negotiation is complete
    FEATURES_OK = 3,
    /// Indicates that the driver is set up and ready to drive the device
    DRIVER_OK = 2,
    /// Indicates that the device has experienced an error from which it can't recover
    DEVICE_NEEDS_RESET = 6,
}
impl Into<usize> for DeviceStatusBit {
    #[inline]
    fn into(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct DeviceStatus(u32);
impl DeviceStatus {
    #[inline]
    fn reset() -> Self {
        Self(0)
    }
}
impl BitSet for DeviceStatus {
    type Bits = u32;
    type BitEnum = DeviceStatusBit;

    #[inline]
    fn bits(&self) -> &u32 {
        &self.0
    }

    #[inline]
    fn bits_mut(&mut self) -> &mut u32 {
        &mut self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FeatureBit {
    /// Device supports request barriers
    BARRIERS = 0,
    /// Maximum size of any single segment is in `size_max`
    SIZE_MAX = 1,
    /// Maximum number of segments in a request is in  `seg_max`
    SEG_MAX = 2,
    /// Disk-style geometry is specified in `geometry`
    GEOMETRY = 4,
    /// Device is read-only
    RO = 5,
    /// Block size of disk is in `blk_size`
    BLK_SIZE = 6,
    /// Device supports scsi packet commands
    SCSI = 7,
    /// Cache flush command support
    FLUSH = 9,
    /// Device exports information on optimal I/O alignment
    TOPOLOGY = 10,
    /// Device can toggle its cache between writeback and writethrough modes
    CONFIG_WCE = 11,
    /// Device supports multiqueue
    MQ = 12,
    /// Device can support discard command, maximum discard sectors size is in `max_discard_sectors` and maximum discard segment number is in `max_discard_seg`
    DISCARD = 13,
    /// Device can support write zeroes command, maximum write zeroes sectors size is in `max_write_zeroes_sectors` and maximum write zeroes segment number is in `max_write_zeroes_seg`
    WRITE_ZEROES = 14,

    // device independent
    NOTIFY_ON_EMPTY = 24,
    ANY_LAYOUT = 27,
    RING_INDIRECT_DESC = 28,
    RING_EVENT_IDX = 29,
    UNUSED = 30,
}
impl Into<usize> for FeatureBit {
    #[inline]
    fn into(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct BlockFeatures(u32);
impl BlockFeatures {
    #[inline]
    fn empty() -> Self {
        Self(0)
    }
}
impl BitSet for BlockFeatures {
    type Bits = u32;
    type BitEnum = FeatureBit;

    #[inline]
    fn bits(&self) -> &u32 {
        &self.0
    }

    #[inline]
    fn bits_mut(&mut self) -> &mut u32 {
        &mut self.0
    }
}

#[repr(C)]
struct BlkRequest {
    req_type: BlqRequestType,
    __reserved1: u32,
    sector: u64,
}

// TODO: data buf type?

#[repr(C)]
struct BlkResponse {
    status: BlkResponseStatus,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
enum BlqRequestType {
    /// Read
    IN = 0,
    /// Write
    OUT = 1,
    /// Flush
    FLUSH = 4,
    /// Discard
    DISCARD = 11,
    /// Write zeroes
    WRITE_ZEROES = 13,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
enum BlkResponseStatus {
    OK = 0,
    IOERR = 1,
    UNSUPP = 2,
    NOT_READY = 199, // can be any value other than the first 3
}

#[derive(Clone, Copy)]
#[repr(transparent)]
struct Addr(u64);

#[derive(Clone, Copy)]
#[repr(transparent)]
struct DescrIdx(u16);

#[repr(C, align(16))]
struct QueueDescriptior {
    addr: Addr,
    len: u32,
    flags: QueueDescriptorFlags,
    next: DescrIdx, // index
}

#[repr(C)]
/// Written by the driver, read by the device (except `idx` field)
struct AvailRing {
    /// always zero
    flags: u16,
    /// must not be modified by the driver
    idx: DescrIdx,
    ring: [DescrIdx; QUEUE_SIZE],
    unused: u16,
}

#[repr(C)]
/// Driver should only read this, never write
struct UsedRing {
    flags: u16,
    idx: DescrIdx,
    ring: [UsedElem; QUEUE_SIZE],
}

/// same value as DescrIdx, but represented as u32 instead of u16
#[repr(transparent)]
struct ElemId(u32);

#[repr(C)]
struct UsedElem {
    id: ElemId,
    len: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct QueueDescriptorFlags(u16);
impl QueueDescriptorFlags {
    #[inline]
    fn empty() -> Self {
        Self(0)
    }
}
impl BitSet for QueueDescriptorFlags {
    type Bits = u16;
    type BitEnum = QueueDescriptorFlagBit;

    #[inline]
    fn bits(&self) -> &u16 {
        &self.0
    }

    #[inline]
    fn bits_mut(&mut self) -> &mut u16 {
        &mut self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum QueueDescriptorFlagBit {
    NEXT = 0,
    WRITE = 1,
    INDIRECT = 2,
}
impl Into<usize> for QueueDescriptorFlagBit {
    #[inline]
    fn into(self) -> usize {
        self as usize
    }
}

// BitSet helpers

trait BitSet {
    type Bits: PrimInt + Unsigned + BitField + core::ops::BitAnd<Self::Bits, Output = Self::Bits>;
    type BitEnum: Into<usize> + core::fmt::Debug;

    fn bits(&self) -> &Self::Bits;
    fn bits_mut(&mut self) -> &mut Self::Bits;

    #[inline]
    fn has(&self, bit: Self::BitEnum) -> bool {
        self.bits().get_bit(bit.into())
    }

    #[inline]
    fn set(&mut self, bit: Self::BitEnum, val: bool) {
        self.bits_mut().set_bit(bit.into(), val);
    }

    #[inline]
    fn disable(&mut self, disabled_bitset: Self)
    where
        Self: Sized,
    {
        *self.bits_mut() = *self.bits() & !*disabled_bitset.bits()
    }
}

// MMIO helpers

#[derive(Clone, Copy)]
#[repr(transparent)]
struct ReadOnly<T: Copy>(T);

#[derive(Clone, Copy)]
#[repr(transparent)]
struct WriteOnly<T: Copy>(T);

#[derive(Clone, Copy)]
#[repr(transparent)]
struct ReadWrite<T: Copy>(T);

trait VolatileReadable<T> {
    fn read(&self) -> T;
}

trait VolatileWritable<T> {
    fn write(&mut self, val: T);
}

struct MmioPtr<T>(PhysicalAddress, PhantomData<*mut T>);
impl<T> MmioPtr<T> {
    fn new(addr: PhysicalAddress) -> Self {
        MmioPtr(addr, PhantomData)
    }

    fn map<F, R>(&self, f: F) -> MmioPtr<R>
    where
        F: Fn(*mut T) -> *mut R,
    {
        let mapped_ptr = f(self.0.as_byte_ptr_mut().cast::<T>());
        MmioPtr(PhysicalAddress::new(mapped_ptr as usize), PhantomData)
    }

    fn as_ptr(&self) -> *mut T {
        resolve_mmio_addr(self.0).as_byte_ptr_mut().cast::<T>()
    }
}
impl<T> Copy for MmioPtr<T> {}
impl<T> Clone for MmioPtr<T> {
    fn clone(&self) -> Self {
        MmioPtr(self.0.clone(), PhantomData)
    }
}

impl<T: Copy> VolatileReadable<T> for MmioPtr<ReadOnly<T>> {
    fn read(&self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile().clone() }
    }
}

impl<T: Copy> VolatileWritable<T> for MmioPtr<WriteOnly<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}

impl<T: Copy> VolatileReadable<T> for MmioPtr<ReadWrite<T>> {
    fn read(&self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile().clone() }
    }
}

impl<T: Copy> VolatileWritable<T> for MmioPtr<ReadWrite<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}
