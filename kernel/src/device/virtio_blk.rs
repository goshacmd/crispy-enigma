//! VirtIO block device driver
//! See:
//! https://docs.oasis-open.org/virtio/virtio/v1.1/virtio-v1.1.html
//! https://web.eecs.utk.edu/~smarz1/courses/cosc361/notes/virtio/
//! https://osblog.stephenmarz.com/ch9.html
//! https://github.com/rcore-os/virtio-drivers/blob/master/src/transport/mmio.rs

use bit_field::BitField;
use core::marker::PhantomData;

use crate::memory::PhysicalAddress;
use crate::platform::QemuVirtMachine::resolve_mmio_addr;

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

pub struct VirtIOBlk {
    header: MmioPtr<VirtIOHeader>,
}
impl VirtIOBlk {
    pub fn init(base_addr: PhysicalAddress) -> Self {
        let mut blk = VirtIOBlk {
            header: MmioPtr(base_addr, PhantomData),
        };
        blk.init_self();
        blk
    }

    fn init_self(&mut self) {
        // TODO

        let header = self.header;

        if map_field!(header.magic).read() != VIRTIO_MAGIC {
            panic!("could not find virtio disk, mismatching magic");
        }

        if map_field!(header.version).read() != VIRTIO_VERSION {
            panic!("could not find virtio disk, mismatching version");
        }

        if map_field!(header.device_id).read() != VIRTIO_BLK_DEV_ID {
            panic!("could not find virtio disk, mismatching device id");
        }

        if map_field!(header.vendor_id).read() != VIRTIO_VENDOR {
            panic!("could not find virtio disk, mismatching vendor id");
        }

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
    device_features: ReadOnly<u32>,
    device_features_sel: WriteOnly<u32>,
    __reserved1: [u32; 2],
    driver_features: ReadOnly<u32>,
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
}

#[derive(Clone, Copy)]
#[repr(transparent)]
struct DeviceStatus(u32);
impl DeviceStatus {
    #[inline]
    fn acknowledge(&self) -> bool {
        self.0.get_bit(0)
    }

    #[inline]
    fn set_acknowledge(&mut self, v: bool) {
        self.0.set_bit(0, v);
    }

    #[inline]
    fn driver(&self) -> bool {
        self.0.get_bit(1)
    }

    #[inline]
    fn set_driver(&mut self, v: bool) {
        self.0.set_bit(1, v);
    }

    #[inline]
    fn failed(&self) -> bool {
        self.0.get_bit(7)
    }

    #[inline]
    fn set_failed(&mut self, v: bool) {
        self.0.set_bit(7, v);
    }

    #[inline]
    fn features_ok(&self) -> bool {
        self.0.get_bit(3)
    }

    #[inline]
    fn set_features_ok(&mut self, v: bool) {
        self.0.set_bit(3, v);
    }

    #[inline]
    fn driver_ok(&self) -> bool {
        self.0.get_bit(2)
    }

    #[inline]
    fn set_driver_ok(&mut self, v: bool) {
        self.0.set_bit(2, v);
    }

    #[inline]
    fn device_needs_reset(&self) -> bool {
        self.0.get_bit(6)
    }

    #[inline]
    fn set_device_needs_reset(&mut self, v: bool) {
        self.0.set_bit(6, v);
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
