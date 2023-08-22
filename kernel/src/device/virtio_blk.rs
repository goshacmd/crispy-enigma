//! VirtIO block device driver

use crate::memory::PhysicalAddress;
use crate::platform::QemuVirtMachine::resolve_mmio_addr;

const VIRTIO_MAGIC: u32 = 0x74_72_69_76; // "triv" ("virt" in little-endian)
const VIRTIO_VERSION: u32 = 2;
const VIRTIO_VENDOR: u32 = 0x554d4551;
const VIRTIO_BLK_DEV_ID: u32 = 2;

pub struct VirtIOBlk {
    registers: VirtIORegisters,
}
impl VirtIOBlk {
    pub fn init(base_addr: PhysicalAddress) -> Self {
        let mut blk = VirtIOBlk {
            registers: VirtIORegisters { base_addr },
        };
        blk.init_self();
        blk
    }

    fn init_self(&mut self) {
        // TODO

        let magic = self.registers.magic().read();
        if magic != VIRTIO_MAGIC {
            panic!("could not find virtio disk, mismatching magic");
        }

        let version = self.registers.version().read();
        if version != VIRTIO_VERSION {
            panic!("could not find virtio disk, mismatching version");
        }

        let dev_id = self.registers.device_id().read();
        if dev_id != VIRTIO_BLK_DEV_ID {
            panic!("could not find virtio disk, mismatching device id");
        }

        let vendor_id = self.registers.vendor_id().read();
        if vendor_id != VIRTIO_VENDOR {
            panic!("could not find virtio disk, mismatching vendor id");
        }

        // TODO: read capacity, etc
    }

    pub fn handle_interrupt(&self) {
        // TODO
    }
}

struct VirtIORegisters {
    base_addr: PhysicalAddress,
}
impl VirtIORegisters {
    #[inline]
    fn magic(&self) -> Register {
        self.reg(0x000)
    }

    #[inline]
    fn version(&self) -> Register {
        self.reg(0x004)
    }

    #[inline]
    fn device_id(&self) -> Register {
        self.reg(0x008)
    }

    #[inline]
    fn vendor_id(&self) -> Register {
        self.reg(0x00c)
    }

    #[inline]
    fn reg(&self, offset: usize) -> Register {
        Register(self.base_addr.offset_by(offset))
    }
}

#[repr(transparent)]
struct Register(PhysicalAddress);
impl Register {
    #[inline]
    fn read(&self) -> u32 {
        unsafe { self.ptr().read_volatile() }
    }

    #[inline]
    fn write(&self, val: u32) {
        unsafe { self.ptr().write_volatile(val) }
    }

    #[inline]
    fn ptr(&self) -> *mut u32 {
        unsafe { resolve_mmio_addr(self.0).as_byte_ptr_mut().cast::<u32>() }
    }
}
