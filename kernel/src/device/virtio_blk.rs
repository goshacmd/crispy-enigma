//! VirtIO block device driver
//! See:
//! https://docs.oasis-open.org/virtio/virtio/v1.1/virtio-v1.1.html
//! https://web.eecs.utk.edu/~smarz1/courses/cosc361/notes/virtio/
//! https://osblog.stephenmarz.com/ch9.html
//! https://github.com/rcore-os/virtio-drivers/blob/master/src/transport/mmio.rs

use bit_field::BitField;
use core::marker::PhantomData;

use crate::memory::{phys, PhysicalAddress, PAGE_SIZE};
use crate::platform::QemuVirtMachine::{map_mmio_addr, resolve_mmio_addr};

/// Allows to get `MmioPtr<S>` from `MmioPtr<T>` using `t.s` syntax
macro_rules! map_field {
    ($vol:ident.$place:ident) => {{
        $vol.map(|ptr| unsafe { core::ptr::addr_of_mut!((*ptr).$place) })
    }};
}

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
pub enum DeviceInitError {
    Discovery(DeviceDiscoveryError),
    FeatureNegotiation,
    Queue0InUse,
    Queue0Absent,
    MaxQueueTooShort,
}

const QUEUE_SIZE: u32 = 8; // must be a power of two

pub struct VirtIOBlk {
    header: MmioPtr<VirtIOHeader>,
}
impl VirtIOBlk {
    pub fn init(base_addr: PhysicalAddress) -> Result<Self, DeviceInitError> {
        let mut blk = VirtIOBlk {
            header: MmioPtr(base_addr, PhantomData),
        };
        blk.init_self()?;
        Ok(blk)
    }

    fn init_self(&mut self) -> Result<(), DeviceInitError> {
        // TODO

        let header = self.header;

        if map_field!(header.magic).read() != VIRTIO_MAGIC {
            return Err(DeviceInitError::Discovery(
                DeviceDiscoveryError::MagicMismatch,
            ));
        }

        if map_field!(header.version).read() != VIRTIO_VERSION {
            return Err(DeviceInitError::Discovery(
                DeviceDiscoveryError::VersionMismatch,
            ));
        }

        if map_field!(header.device_id).read() != VIRTIO_BLK_DEV_ID {
            return Err(DeviceInitError::Discovery(
                DeviceDiscoveryError::DeviceIdMismatch,
            ));
        }

        if map_field!(header.vendor_id).read() != VIRTIO_VENDOR {
            return Err(DeviceInitError::Discovery(
                DeviceDiscoveryError::VendorIdMismatch,
            ));
        }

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
        features.set(FeatureBit::RO, false);
        features.set(FeatureBit::SCSI, false);
        features.set(FeatureBit::CONFIG_WCE, false);
        features.set(FeatureBit::MQ, false);
        features.set(FeatureBit::ANY_LAYOUT, false);
        features.set(FeatureBit::RING_EVENT_IDX, false);
        features.set(FeatureBit::RING_INDIRECT_DESC, false);
        map_field!(header.driver_features).write(features);

        // tell the device that feature negotiation is complete
        status.set(DeviceStatusBit::FEATURES_OK, true);
        status_reg.write(status);

        // re-read status to make sure that FEATURES_OK is still set
        if !status_reg.read().has(DeviceStatusBit::FEATURES_OK) {
            return Err(DeviceInitError::FeatureNegotiation);
        }

        // initialize queue 0
        map_field!(header.queue_sel).write(0);
        // ensure queue 0 is not in use
        if map_field!(header.queue_ready).read() != 0 {
            return Err(DeviceInitError::Queue0InUse);
        }

        // check max queue size
        let queue_num_max = map_field!(header.queue_num_max).read();
        if queue_num_max == 0 {
            return Err(DeviceInitError::Queue0Absent);
        }
        if queue_num_max < QUEUE_SIZE {
            return Err(DeviceInitError::MaxQueueTooShort);
        }

        let config = map_field!(header.config);
        let capacity_sectors = map_field!(config.capacity_low).read() as u64
            | (map_field!(config.capacity_high).read() as u64) << 32;
        let capacity_kb = capacity_sectors / 2;

        Ok(())

        // TODO: read capacity, etc
    }

    pub fn handle_interrupt(&self) {
        // TODO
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
    capacity_low: ReadOnly<u32>,
    capacity_high: ReadOnly<u32>,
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
    fn into(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
struct DeviceStatus(u32);
impl DeviceStatus {
    #[inline]
    fn reset() -> Self {
        DeviceStatus(0)
    }
}
impl BitSet<u32, DeviceStatusBit> for DeviceStatus {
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
    fn into(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
struct BlockFeatures(u32);
impl BitSet<u32, FeatureBit> for BlockFeatures {
    #[inline]
    fn bits(&self) -> &u32 {
        &self.0
    }

    #[inline]
    fn bits_mut(&mut self) -> &mut u32 {
        &mut self.0
    }
}

trait BitSet<Bits: BitField, BitEnum: Into<usize> + core::fmt::Debug> {
    fn bits(&self) -> &Bits;
    fn bits_mut(&mut self) -> &mut Bits;

    #[inline]
    fn has(&self, bit: BitEnum) -> bool {
        self.bits().get_bit(bit.into())
    }

    #[inline]
    fn set(&mut self, bit: BitEnum, val: bool) {
        self.bits_mut().set_bit(bit.into(), val);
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
