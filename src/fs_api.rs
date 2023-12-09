use crate::layout::InodeNumber;
use crate::{Path, ShortAsciiString};

// TODO: mkdir, files in dirs/hierarchies, etc
// TODO: enums for error values?
// TODO: path type

pub struct DirectoryEntry {
    pub filename: ShortAsciiString,
    pub inode_num: InodeNumber,
}

pub enum FileType {
    RegularFile,
    Directory,
}

pub struct Stat {
    pub inode_num: InodeNumber,
    pub size_bytes: u64,
    pub filetype: FileType,
}

pub trait FsApi {
    fn mkdir(&mut self, path: &Path) -> Result<InodeNumber, &'static str>;

    fn touch(&mut self, path: &Path) -> Result<InodeNumber, &'static str>;

    fn read_file_all(&mut self, path: &Path) -> Result<Vec<u8>, &'static str>;

    fn write_file_all(&mut self, path: &Path, content: &[u8]) -> Result<(), &'static str>;

    fn read_dir(&mut self, path: &Path) -> Result<Vec<DirectoryEntry>, &'static str>;

    fn stat(&mut self, path: &Path) -> Result<Stat, &'static str>;
}
