use alloc::vec::Vec;

use crate::layout::InodeNumber;
use crate::{Path, ShortAsciiString};

// TODO: remove files & empty directories, etc
// TODO: enums for error values?
// TODO: path type

#[derive(Debug)]
pub struct DirectoryEntry {
    pub filename: ShortAsciiString,
    pub inode_num: InodeNumber,
}

#[derive(Debug)]
pub enum FileType {
    RegularFile,
    Directory,
}

#[derive(Debug)]
pub struct Stat {
    pub inode_num: InodeNumber,
    pub size_bytes: u64,
    pub filetype: FileType,
}

pub trait FsApi {
    async fn mkdir(&mut self, path: &Path) -> Result<InodeNumber, &'static str>;

    async fn touch(&mut self, path: &Path) -> Result<InodeNumber, &'static str>;

    async fn read_file_all(&mut self, path: &Path) -> Result<Vec<u8>, &'static str>;

    async fn write_file_all(&mut self, path: &Path, content: &[u8]) -> Result<(), &'static str>;

    async fn read_dir(&mut self, path: &Path) -> Result<Vec<DirectoryEntry>, &'static str>;

    async fn stat(&mut self, path: &Path) -> Result<Stat, &'static str>;
}
