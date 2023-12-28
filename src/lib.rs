#![cfg_attr(not(test), no_std)]

pub mod block_device;
mod fs;
pub mod fs_api;
mod fs_debug_walker;
mod layout;
mod path;
mod short_string;
mod sliced_block_device;

pub use fs::{mkfs, Fs};
pub use fs_api::FsApi;
pub use path::Path;
pub use short_string::ShortAsciiString;

use crate::block_device::{BlockDevice, SectorBuf};
use crate::layout::SECTOR_SIZE;

extern crate alloc;

// TODO: block device: helpers to read into arbitrary length buffers instead of fixed size (block/sector) buffers
// TODO: pool of buffers for reads, to avoid allocations

// TODO: avoid stack allocations of buffers, allocate on the heap directly

// TODO: better tests

// TODO: locks/etc

// TODO: multi-block files
// TODO: multi-level block pointers
// TODO: delete files
// TODO: rename files
// TODO: arbitrary-length file names (affects encoding/decoding)
// TODO: symlinks
// TODO: metadata - created at, updated at, etc
// TODO: better read/write api? (instead of reading/writing all at once)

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

    async fn read(&mut self, sector: usize, dest: &mut SectorBuf) -> Result<(), &'static str> {
        if sector >= self.size / SECTOR_SIZE {
            return Err("trying to read an out-of-bounds sector");
        }

        let src = &self.mem[(sector * SECTOR_SIZE)] as *const _;
        unsafe {
            core::ptr::copy(src, &mut dest.0 as *mut _, SECTOR_SIZE);
        }
        Ok(())
    }

    async fn write(&mut self, sector: usize, src: &SectorBuf) -> Result<(), &'static str> {
        if sector >= self.size / SECTOR_SIZE {
            return Err("trying to read an out-of-bounds sector");
        }

        let dst = &mut self.mem[(sector * SECTOR_SIZE)] as *mut _;
        unsafe {
            core::ptr::copy(&src.0 as *const _, dst, SECTOR_SIZE);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::fs_debug_walker::print_fs_debug;

    macro_rules! aw {
        ($e:expr) => {
            tokio_test::block_on($e)
        };
    }

    struct Out {
        stdout: std::io::Stdout,
    }
    impl Out {
        fn get() -> Self {
            Out {
                stdout: std::io::stdout(),
            }
        }
    }

    impl core::fmt::Write for Out {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            write!(self.stdout, "{}", s).map_err(|_| core::fmt::Error)
        }
    }

    #[test]
    fn it_works() {
        let mut img_buf = vec![0; FS_SIZE];
        const FS_SIZE: usize = 10 * 1024 * 1024;
        let mut dev = InMemoryBlockDev::new(img_buf.as_mut());

        aw! {
            async {
                mkfs(&mut dev).await;

                // TODO: ad-hoc fn to read newly created fs?

                let mut fs = Fs::init(&mut dev).await.expect("could not read fs");

                let path = Path::parse("/test").unwrap();
                let test_data = "sample".as_bytes();
                fs.touch(&path).await.expect("could not create file");
                fs.write_file_all(&path, test_data)
                    .await
                    .expect("could not write to file");

                let path = Path::parse("/a.txt").unwrap();
                let test_data = "aabb".as_bytes();
                fs.touch(&path).await.expect("could not create file");
                fs.write_file_all(&path, test_data)
                    .await
                    .expect("could not write to file");

                let path = Path::parse("/emp.txt").unwrap();
                fs.touch(&path).await.expect("could not create file");

                let path = Path::parse("/mydir").unwrap();
                fs.mkdir(&path).await.expect("could not make dir");

                let path = Path::parse("/mydir/fi").unwrap();
                fs.touch(&path).await.expect("could not create file");

                let root_entries = fs.read_dir(&Path::parse("/").unwrap()).await.unwrap();
                assert_eq!(root_entries.len(), 4);

                let root_filenames: Vec<String> =
                    root_entries.iter().map(|e| e.filename.to_str()).collect();

                assert_eq!(root_filenames, ["test", "a.txt", "emp.txt", "mydir"]);

                let mydir_entries = fs.read_dir(&Path::parse("/mydir").unwrap()).await.unwrap();
                assert_eq!(mydir_entries.len(), 1);
                assert_eq!(mydir_entries[0].filename.to_str(), "fi");

                print_fs_debug(&mut Out::get(), &mut fs).await;

                assert_eq!(4, 4);
            }
        }
    }
}
