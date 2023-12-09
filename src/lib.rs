mod block_device;
mod file_block_dev;
mod fs;
mod fs_api;
mod fs_debug_walker;
mod in_memory_block_dev;
mod layout;
mod path;
mod short_string;
mod sliced_block_device;

pub use fs::{mkfs, Fs};
pub use fs_api::FsApi;
pub use path::Path;
pub use short_string::ShortAsciiString;

// TODO: block device: helpers to read into arbitrary length buffers instead of fixed size (block/sector) buffers
// TODO: do not align raw buffers, but do ensure alignment when needing to parse these as data structures

// TODO: avoid stack allocations of buffers, allocate on the heap directly

// TODO: better tests

// TODO: async
// TODO: locks/etc

// TODO: delete files
// TODO: rename files
// TODO: arbitrary-length file names (affects encoding/decoding)
// TODO: symlinks
// TODO: metadata - created at, updated at, etc
// TODO: better read/write api? (instead of reading/writing all at once)

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_debug_walker::print_fs_debug;
    use crate::in_memory_block_dev::InMemoryBlockDev;

    #[test]
    fn it_works() {
        let mut img_buf = vec![0; FS_SIZE];
        const FS_SIZE: usize = 10 * 1024 * 1024;
        let mut dev = InMemoryBlockDev::new(img_buf.as_mut());

        mkfs(&mut dev);

        // TODO: ad-hoc fn to read newly created fs?

        let mut fs = Fs::init(&mut dev).expect("could not read fs");

        let path = Path::parse("/test").unwrap();
        let test_data = "sample".as_bytes();
        fs.touch(&path).expect("could not create file");
        fs.write_file_all(&path, test_data)
            .expect("could not write to file");

        let path = Path::parse("/a.txt").unwrap();
        let test_data = "aabb".as_bytes();
        fs.touch(&path).expect("could not create file");
        fs.write_file_all(&path, test_data)
            .expect("could not write to file");

        let path = Path::parse("/emp.txt").unwrap();
        fs.touch(&path).expect("could not create file");

        let path = Path::parse("/mydir").unwrap();
        fs.mkdir(&path).expect("could not make dir");

        let path = Path::parse("/mydir/fi").unwrap();
        fs.touch(&path).expect("could not create file");

        let root_entries = fs.read_dir(&Path::parse("/").unwrap()).unwrap();
        assert_eq!(root_entries.len(), 4);

        let root_filenames: Vec<String> =
            root_entries.iter().map(|e| e.filename.to_str()).collect();

        assert_eq!(root_filenames, ["test", "a.txt", "emp.txt", "mydir"]);

        let mydir_entries = fs.read_dir(&Path::parse("/mydir").unwrap()).unwrap();
        assert_eq!(mydir_entries.len(), 1);
        assert_eq!(mydir_entries[0].filename.to_str(), "fi");

        print_fs_debug(&mut fs);

        assert_eq!(4, 4);
    }
}
