use alloc::vec::Vec;
use core::future::Future;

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
    fn mkdir(&mut self, path: &Path) -> impl Future<Output = Result<InodeNumber, &'static str>>;

    fn touch(&mut self, path: &Path) -> impl Future<Output = Result<InodeNumber, &'static str>>;

    fn read_file_all(&mut self, path: &Path)
        -> impl Future<Output = Result<Vec<u8>, &'static str>>;

    fn write_file_all(
        &mut self,
        path: &Path,
        content: &[u8],
    ) -> impl Future<Output = Result<(), &'static str>>;

    fn read_dir(
        &mut self,
        path: &Path,
    ) -> impl Future<Output = Result<Vec<DirectoryEntry>, &'static str>>;

    fn stat(&mut self, path: &Path) -> impl Future<Output = Result<Stat, &'static str>>;
}
