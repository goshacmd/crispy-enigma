use crate::block_device::{BlockDevice, SectorBuf};
use crate::layout::SECTOR_SIZE;

pub struct InMemoryBlockDev<'a> {
    mem: &'a mut [u8],
    size: usize,
}

impl<'a> InMemoryBlockDev<'a> {
    pub fn new(mem: &'a mut [u8]) -> Self {
        let size = mem.len();
        InMemoryBlockDev { mem, size }
    }
}

impl<'a> BlockDevice for InMemoryBlockDev<'a> {
    fn size(&self) -> usize {
        self.size
    }

    fn read(&mut self, sector: usize, dest: &mut SectorBuf) {
        let src = &self.mem[(sector * SECTOR_SIZE)] as *const _;
        unsafe {
            core::ptr::copy(src, &mut dest.0 as *mut _, SECTOR_SIZE);
        }
    }

    fn write(&mut self, sector: usize, src: &SectorBuf) {
        let dst = &mut self.mem[(sector * SECTOR_SIZE)] as *mut _;
        unsafe { core::ptr::copy(&src.0 as *const _, dst, SECTOR_SIZE) }
    }
}
