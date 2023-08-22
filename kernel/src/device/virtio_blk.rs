//! VirtIO block device driver

use crate::memory::PhysicalAddress;
use crate::platform::QemuVirtMachine::resolve_mmio_addr;

pub struct VirtIOBlk {
    base_addr: PhysicalAddress,
}
impl VirtIOBlk {
    pub fn init(base_addr: PhysicalAddress) -> Self {
        let blk = VirtIOBlk { base_addr };
        blk.init_self();
        blk
    }

    fn init_self(&self) {
        // TODO
    }

    pub fn handle_interrupt(&self) {
        // TODO
    }
}
