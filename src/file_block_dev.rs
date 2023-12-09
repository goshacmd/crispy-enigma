use std::io::Write;
use std::io::{Read, Seek, SeekFrom};

use crate::block_device::{BlockDevice, SectorBuf};
use crate::layout::SECTOR_SIZE;

pub struct FileBlockDev {
    file: std::fs::File,
    size: usize,
}

impl FileBlockDev {
    pub fn from_file(file: std::fs::File, size: usize) -> Self {
        FileBlockDev { file, size }
    }
}

impl BlockDevice for FileBlockDev {
    fn size(&self) -> usize {
        self.size
    }

    fn read(&mut self, sector: usize, dest: &mut SectorBuf) {
        self.file
            .seek(SeekFrom::Start((sector * SECTOR_SIZE) as u64));
        self.file.read_exact(&mut dest.0);
    }

    fn write(&mut self, sector: usize, src: &SectorBuf) {
        self.file
            .seek(SeekFrom::Start((sector * SECTOR_SIZE) as u64));
        self.file.write_all(&src.0);
    }
}
