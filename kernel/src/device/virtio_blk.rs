//! VirtIO block device driver
//! See:
//! https://docs.oasis-open.org/virtio/virtio/v1.1/virtio-v1.1.html
//! https://web.eecs.utk.edu/~smarz1/courses/cosc361/notes/virtio/
//! https://osblog.stephenmarz.com/ch9.html
//! https://github.com/rcore-os/virtio-drivers/blob/master/src/transport/mmio.rs

use alloc::boxed::Box;
use bit_field::BitField;
use core::marker::PhantomData;
use core::mem::size_of;
use core::ops::{Index, IndexMut};
use core::ptr::NonNull;
use core::sync::atomic::{fence, Ordering};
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
        let mut transport = VirtIOBlkMMIOTransport::new(MmioPtr::new(base_addr))
            .map_err(|err| DeviceInitError::Discovery(err))?;

        let mut disable_features = BlockFeatures::empty();
        disable_features.set(FeatureBit::RO, true);
        disable_features.set(FeatureBit::SCSI, true);
        disable_features.set(FeatureBit::ConfigWCE, true);
        disable_features.set(FeatureBit::MQ, true);
        disable_features.set(FeatureBit::AnyLayout, true);
        disable_features.set(FeatureBit::RingEventIdx, true);
        disable_features.set(FeatureBit::RingIndirectDesc, true);

        transport
            .begin_init(disable_features)
            .map_err(|_| DeviceInitError::FeatureNegotiation)?;

        let queue =
            VirtIOBlkQueue::new(&mut transport).map_err(|err| DeviceInitError::Queue(err))?;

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

    pub fn request_read_block(&mut self, sector_id: u64) -> ReadResultToken {
        let buf = Box::new([0; SECTOR_SIZE]); // TODO: variable size?

        let result_token = self
            .queue
            .add_block_request(
                BlkRequest {
                    req_type: BlqRequestType::In,
                    __reserved1: 0,
                    sector: sector_id,
                },
                buf,
                &mut self.transport,
            )
            .unwrap();

        ReadResultToken(result_token)
    }

    pub fn handle_interrupt(&mut self) {
        fence(Ordering::SeqCst);

        self.transport.ack_interrupt();

        // FIXME: why is this not getting called anymore?
        // TODO: detect which req caused the interrupt and handle that

        let used = unsafe { self.queue.used.as_mut() };
        let desc = unsafe { self.queue.desc.as_mut() };
        while self.queue.seen_used_idx != used.idx.0 as u32 {
            let used_elem = &used.ring[self.queue.seen_used_idx as usize % QUEUE_SIZE];
            let desc_idx = &used_elem.id;
            let req_descr = &desc[*desc_idx];
            let buf_descr = &desc[req_descr.next];
            let resp_descr = &desc[buf_descr.next];

            let req = unsafe {
                let req_ptr = req_descr.addr.0 as *mut BlkRequest;
                Box::from_raw(req_ptr)
            };
            let buf = unsafe {
                let buf_ptr = buf_descr.addr.0 as *mut u8;
                let buf_slice_ptr = core::ptr::slice_from_raw_parts_mut(buf_ptr, SECTOR_SIZE);
                Box::from_raw(buf_slice_ptr)
            };
            let resp = unsafe {
                let resp_ptr = resp_descr.addr.0 as *mut BlkResponse;
                Box::from_raw(resp_ptr)
            };

            // TODO: save buf to redeem later?
            println!("{:?} - {:02x}", resp.status, buf[0]);

            // TODO: free indices of all three descriptors

            self.queue.seen_used_idx = (self.queue.seen_used_idx + 1) % QUEUE_SIZE as u32;
        }

        // panic!("cannot handle virtio block interrupt");
        // TODO
    }
}

#[repr(transparent)]
pub struct ReadResultToken(QueueResultToken);

#[repr(transparent)]
struct QueueResultToken(u16);

struct VirtIOBlkQueue {
    // pointer to array of descriptors. must be page size aligned
    desc: NonNull<[QueueDescriptior]>,
    // pointer to available ring. must be page size aligned
    avail: NonNull<AvailRing>,
    // pointer to used ring. must be page size aligned
    used: NonNull<UsedRing>,
    seen_used_idx: u32,
    // keeps track of whether a given ID is free
    free_count: usize,
    free: [bool; QUEUE_SIZE],
}
impl VirtIOBlkQueue {
    fn new(transport: &mut VirtIOBlkMMIOTransport) -> Result<Self, QueueInitError> {
        // initialize queue 0
        transport.select_queue();
        // ensure queue 0 is not in use
        if transport.is_queue_ready() {
            return Err(QueueInitError::Queue0InUse);
        }

        // check max queue size
        let queue_num_max = transport.get_queue_num_max();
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

        transport.setup_queue(
            QUEUE_SIZE as u32,
            desc_ptr as u64,
            avail_ptr as u64,
            used_ptr as u64,
        );

        Ok(VirtIOBlkQueue {
            desc: NonNull::new(desc_slice_ptr).unwrap(),
            avail: NonNull::new(avail_ptr).unwrap(),
            used: NonNull::new(used_ptr).unwrap(),
            seen_used_idx: 0,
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
        if !self.free[idx.0 as usize] {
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

    fn add_block_request(
        &mut self,
        req: BlkRequest,
        buf_box: Box<[u8; SECTOR_SIZE]>,
        transport: &mut VirtIOBlkMMIOTransport,
    ) -> Result<QueueResultToken, ()> {
        assert!(buf_box.len() > 0);
        assert!(buf_box.len() % SECTOR_SIZE == 0);

        let (id1, id2, id3) = self.alloc_3_desc_idx().ok_or(())?;

        // TODO: since Box::leak is used, this memory needs to be freed when popping

        let boxed_req = Box::leak(Box::new(req));
        let req_addr = boxed_req as *mut BlkRequest as u64;
        let req_desc = QueueDescriptior {
            addr: Addr(req_addr),
            len: size_of::<BlkRequest>() as u32,
            flags: QueueDescriptorFlags::empty().add(QueueDescriptorFlagBit::Next),
            next: id2,
        };

        // TODO: ownership of buf?
        // TODO: refactor this

        let buf = Box::leak(buf_box);
        let buf_addr = buf.as_ptr() as *mut u8 as u64;
        let buf_desc = QueueDescriptior {
            addr: Addr(buf_addr),
            len: buf.len() as u32,
            flags: QueueDescriptorFlags::empty()
                .add(QueueDescriptorFlagBit::Write)
                .add(QueueDescriptorFlagBit::Next),
            next: id3,
        };

        let boxed_resp = Box::leak(Box::new(BlkResponse {
            status: BlkResponseStatus::NotReady,
        }));
        let resp_addr = boxed_resp as *mut _ as u64;
        let resp_desc = QueueDescriptior {
            addr: Addr(resp_addr),
            len: size_of::<BlkResponse>() as u32,
            flags: QueueDescriptorFlags::empty().add(QueueDescriptorFlagBit::Write),
            next: DescrIdx(0),
        };

        let desc = unsafe { self.desc.as_mut() };
        desc[id1] = req_desc;
        desc[id2] = buf_desc;
        desc[id3] = resp_desc;

        let avail = unsafe { self.avail.as_mut() };
        let avail_idx = avail.idx.0 as usize % (QUEUE_SIZE as usize);
        avail.ring[avail_idx] = id1;

        fence(Ordering::SeqCst);

        avail.idx.0 += 1;

        fence(Ordering::SeqCst);

        transport.notify();

        Ok(QueueResultToken(id1.0))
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
        status.set(DeviceStatusBit::Acknowledge, true);
        status_reg.write(status);
        // driver status bit
        status.set(DeviceStatusBit::Driver, true);
        status_reg.write(status);

        // negotiate features
        let mut features = map_field!(header.device_features).read();
        features.disable(disable_features);
        map_field!(header.driver_features).write(features);

        // tell the device that feature negotiation is complete
        status.set(DeviceStatusBit::FeaturesOk, true);
        status_reg.write(status);

        // re-read status to make sure that FEATURES_OK is still set
        if !status_reg.read().has(DeviceStatusBit::FeaturesOk) {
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
        status.set(DeviceStatusBit::DriverOk, true);
        status_reg.write(status);
    }

    #[inline]
    fn select_queue(&mut self) {
        let header = self.header;
        // only one queue (#0) for blk device
        map_field!(header.queue_sel).write(0);
    }

    #[inline]
    fn is_queue_ready(&mut self) -> bool {
        let header = self.header;
        map_field!(header.queue_ready).read() != 0
    }

    #[inline]
    fn get_queue_num_max(&mut self) -> u32 {
        let header = self.header;
        map_field!(header.queue_num_max).read()
    }

    #[inline]
    fn setup_queue(&mut self, size: u32, desc_addr: u64, avail_addr: u64, used_addr: u64) {
        let header = self.header;

        let (desc_low, desc_high) = u64_to_low_high(desc_addr);
        let (avail_low, avail_high) = u64_to_low_high(avail_addr);
        let (used_low, used_high) = u64_to_low_high(used_addr);

        map_field!(header.queue_desc_low).write(desc_low);
        map_field!(header.queue_desc_high).write(desc_high);
        map_field!(header.queue_driver_low).write(avail_low);
        map_field!(header.queue_driver_high).write(avail_high);
        map_field!(header.queue_device_low).write(used_low);
        map_field!(header.queue_device_high).write(used_high);

        map_field!(header.queue_num).write(size);
        map_field!(header.queue_ready).write(1);
    }

    #[inline]
    fn notify(&mut self) {
        let header = self.header;
        map_field!(header.queue_notify).write(0);
    }

    #[inline]
    fn ack_interrupt(&mut self) {
        let header = self.header;
        let interrupt_status = map_field!(header.interrupt_status).read();
        map_field!(header.interrupt_ack).write(interrupt_status);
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
    Acknowledge = 0,
    /// Indicates that the OS knows how to drive the device
    Driver = 1,
    /// Indicates that something went wrong and the OS gave up on the device
    Failed = 7,
    /// Indicates that the driver has acknowledged all features and feature negotiation is complete
    FeaturesOk = 3,
    /// Indicates that the driver is set up and ready to drive the device
    DriverOk = 2,
    /// Indicates that the device has experienced an error from which it can't recover
    DeviceNeedsReset = 6,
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
    Barriers = 0,
    /// Maximum size of any single segment is in `size_max`
    SizeMax = 1,
    /// Maximum number of segments in a request is in  `seg_max`
    SegMax = 2,
    /// Disk-style geometry is specified in `geometry`
    Geometry = 4,
    /// Device is read-only
    RO = 5,
    /// Block size of disk is in `blk_size`
    BlkSize = 6,
    /// Device supports scsi packet commands
    SCSI = 7,
    /// Cache flush command support
    Flush = 9,
    /// Device exports information on optimal I/O alignment
    Topology = 10,
    /// Device can toggle its cache between writeback and writethrough modes
    ConfigWCE = 11,
    /// Device supports multiqueue
    MQ = 12,
    /// Device can support discard command, maximum discard sectors size is in `max_discard_sectors` and maximum discard segment number is in `max_discard_seg`
    Discard = 13,
    /// Device can support write zeroes command, maximum write zeroes sectors size is in `max_write_zeroes_sectors` and maximum write zeroes segment number is in `max_write_zeroes_seg`
    WriteZeroes = 14,

    // device independent
    NotifyOnEmpty = 24,
    AnyLayout = 27,
    RingIndirectDesc = 28,
    RingEventIdx = 29,
    Unused = 30,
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
    In = 0,
    /// Write
    Out = 1,
    Flush = 4,
    Discard = 11,
    WriteZeroes = 13,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
enum BlkResponseStatus {
    Ok = 0,
    IOErr = 1,
    Unsupp = 2,
    NotReady = 199, // can be any value other than the first 3
}

#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
struct Addr(u64);

#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
struct DescrIdx(u16);

#[repr(C, align(16))]
#[derive(Debug)]
struct QueueDescriptior {
    addr: Addr,
    len: u32,
    flags: QueueDescriptorFlags,
    next: DescrIdx, // index
}

impl Index<DescrIdx> for [QueueDescriptior] {
    type Output = QueueDescriptior;
    fn index(&self, index: DescrIdx) -> &Self::Output {
        &self[index.0 as usize]
    }
}
impl IndexMut<DescrIdx> for [QueueDescriptior] {
    fn index_mut(&mut self, index: DescrIdx) -> &mut Self::Output {
        &mut self[index.0 as usize]
    }
}
impl Index<ElemId> for [QueueDescriptior] {
    type Output = QueueDescriptior;
    fn index(&self, index: ElemId) -> &Self::Output {
        &self[index.0 as usize]
    }
}

#[repr(C)]
#[derive(Debug)]
/// Written by the driver, read by the device (except `idx` field)
struct AvailRing {
    /// always zero
    flags: u16,
    idx: RingIdx,
    ring: [DescrIdx; QUEUE_SIZE],
    unused: u16,
}

impl Index<RingIdx> for AvailRing {
    type Output = DescrIdx;
    fn index(&self, index: RingIdx) -> &Self::Output {
        &self.ring[index.0 as usize]
    }
}
impl IndexMut<RingIdx> for AvailRing {
    fn index_mut(&mut self, index: RingIdx) -> &mut Self::Output {
        &mut self.ring[index.0 as usize]
    }
}

#[repr(C)]
#[derive(Debug)]
/// Driver should only read this, never write
struct UsedRing {
    flags: u16,
    /// must not be modified by the driver
    idx: RingIdx,
    ring: [UsedElem; QUEUE_SIZE],
}

impl Index<RingIdx> for UsedRing {
    type Output = UsedElem;
    fn index(&self, index: RingIdx) -> &Self::Output {
        &self.ring[index.0 as usize]
    }
}

#[repr(transparent)]
#[derive(Debug)]
struct RingIdx(u16);

/// same value as DescrIdx, but represented as u32 instead of u16
#[repr(transparent)]
#[derive(Debug, Clone, Copy)]
struct ElemId(u32);

#[repr(C)]
#[derive(Debug)]
struct UsedElem {
    id: ElemId,
    len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    Next = 0,
    Write = 1,
    Indirect = 2,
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
    fn add(mut self, bit: Self::BitEnum) -> Self
    where
        Self: Sized,
    {
        self.set(bit, true);
        self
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
        MmioPtr(self.0, PhantomData)
    }
}

impl<T: Copy> VolatileReadable<T> for MmioPtr<ReadOnly<T>> {
    fn read(&self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<T: Copy> VolatileWritable<T> for MmioPtr<WriteOnly<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}

impl<T: Copy> VolatileReadable<T> for MmioPtr<ReadWrite<T>> {
    fn read(&self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<T: Copy> VolatileWritable<T> for MmioPtr<ReadWrite<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}
