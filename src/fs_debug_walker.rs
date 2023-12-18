use alloc::string::String;
use alloc::vec::Vec;

use crate::fs_api::{FileType, FsApi};
use crate::Path;

pub async fn print_fs_debug(out: &mut impl core::fmt::Write, fs: &mut impl FsApi) {
    let root_path = Path::parse("/").unwrap();
    let root_dir_contents = fs.read_dir(&root_path).await.unwrap();
    let actual_entries = root_dir_contents.len();

    // TODO: recursive?
    // TODO: tree walker helper?
    writeln!(out, "/ has {} entries", actual_entries);
    for directory_entry in root_dir_contents {
        let name_str = directory_entry.filename.to_str();
        let path = root_path.mk_append(directory_entry.filename);
        let stat = fs.stat(&path).await.unwrap();

        match stat.filetype {
            FileType::RegularFile => {
                if stat.size_bytes == 0 {
                    writeln!(out, "  - {}: *empty*", name_str);
                } else {
                    let content_buf = fs.read_file_all(&path).await.unwrap();
                    let mut content_preview = String::with_capacity(10);
                    for char in &content_buf[0..core::cmp::min(10, content_buf.len())] {
                        content_preview.push(*char as char);
                    }
                    writeln!(out, "  - {}: {}...", name_str, &content_preview);
                }
            }
            FileType::Directory => {
                // TODO: recursive listing
                let contents = fs.read_dir(&path).await.unwrap();
                let contents_txt: Vec<String> =
                    contents.iter().map(|e| e.filename.to_str()).collect();
                writeln!(out, "  - {}: -directory-", name_str);
                writeln!(out, "      has {:?}", contents_txt);
            }
        }
    }
}
