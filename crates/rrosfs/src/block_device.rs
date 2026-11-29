use crate::layout::{BlockNumber, BLOCK_SIZE, SECTOR_SIZE};
use core::future::Future;

pub trait BlockDevice {
    /// Size in bytes
    fn size(&self) -> usize;

    fn size_blocks(&self) -> BlockNumber {
        BlockNumber((self.size() / BLOCK_SIZE) as u32)
    }

    fn read(
        &mut self,
        sector: usize,
        dest: &mut SectorBuf,
    ) -> impl Future<Output = Result<(), &'static str>>;

    fn write(
        &mut self,
        sector: usize,
        buf: &SectorBuf,
    ) -> impl Future<Output = Result<(), &'static str>>;

    fn read_block(
        &mut self,
        block_num: BlockNumber,
        dest: &mut BlockBuf,
    ) -> impl Future<Output = Result<(), &'static str>> {
        async move {
            let block_num = block_num.0 as usize;
            let factor = BLOCK_SIZE / SECTOR_SIZE;
            let first_sector = block_num * factor;
            for (sector_offset, sector_dest) in dest.sectors_mut().enumerate() {
                self.read(first_sector + sector_offset, sector_dest).await?;
            }
            Ok(())
        }
    }

    fn write_block(
        &mut self,
        block_num: BlockNumber,
        src: &BlockBuf,
    ) -> impl Future<Output = Result<(), &'static str>> {
        async move {
            let block_num = block_num.0 as usize;
            let factor = BLOCK_SIZE / SECTOR_SIZE;
            let first_sector = block_num * factor;
            // TODO: how to handle a partially succeeded, partially failed write?
            for (sector_offset, sector_src) in src.sectors().enumerate() {
                self.write(first_sector + sector_offset, sector_src).await?;
            }
            Ok(())
        }
    }
}

#[repr(C)]
pub struct SectorBuf(pub [u8; SECTOR_SIZE]);
impl SectorBuf {
    pub fn empty() -> Self {
        SectorBuf([0; SECTOR_SIZE])
    }
}

#[repr(C)]
pub struct BlockBuf(pub [u8; BLOCK_SIZE]);
impl BlockBuf {
    pub fn empty() -> Self {
        BlockBuf([0; BLOCK_SIZE])
    }

    pub fn sectors<'a>(&'a self) -> SectorOfBlockIter<'a> {
        SectorOfBlockIter {
            block: self,
            offset: 0,
        }
    }

    pub fn sectors_mut<'a>(&'a mut self) -> MutSectorOfBlockIter<'a> {
        MutSectorOfBlockIter {
            block: self,
            offset: 0,
        }
    }
}

pub struct SectorOfBlockIter<'a> {
    block: &'a BlockBuf,
    offset: usize,
}
impl<'a> Iterator for SectorOfBlockIter<'a> {
    type Item = &'a SectorBuf;

    fn next(&mut self) -> Option<Self::Item> {
        let factor = BLOCK_SIZE / SECTOR_SIZE;
        if self.offset == factor {
            return None;
        }

        let sector_buf_ref: &'a SectorBuf = unsafe {
            let first_ptr = self
                .block
                .0
                .as_ptr()
                .offset((SECTOR_SIZE * self.offset) as isize);
            let slice_ptr = core::slice::from_raw_parts(first_ptr, SECTOR_SIZE);
            let buf_ptr: &[u8; SECTOR_SIZE] = slice_ptr.try_into().unwrap();
            let bp = buf_ptr as *const [u8; SECTOR_SIZE] as *const SectorBuf;
            &*bp
        };
        self.offset += 1;
        Some(sector_buf_ref)
    }
}

pub struct MutSectorOfBlockIter<'a> {
    block: &'a mut BlockBuf,
    offset: usize,
}
impl<'a> Iterator for MutSectorOfBlockIter<'a> {
    type Item = &'a mut SectorBuf;

    fn next(&mut self) -> Option<Self::Item> {
        let factor = BLOCK_SIZE / SECTOR_SIZE;
        if self.offset == factor {
            return None;
        }

        let sector_buf_ref: &'a mut SectorBuf = unsafe {
            let first_ptr = self
                .block
                .0
                .as_mut_ptr()
                .offset((SECTOR_SIZE * self.offset) as isize);
            let slice_ptr = core::slice::from_raw_parts_mut(first_ptr, SECTOR_SIZE);
            let buf_ptr: &mut [u8; SECTOR_SIZE] = slice_ptr.try_into().unwrap();
            let bp = buf_ptr as *mut [u8; SECTOR_SIZE] as *mut SectorBuf;
            &mut *bp
        };
        self.offset += 1;
        Some(sector_buf_ref)
    }
}
