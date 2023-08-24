use std::{env, fs, io::Write, path::PathBuf};

fn main() {
    let current_dir = env::current_dir().unwrap();
    let linker_script_path = current_dir.join("src/virt.lds");
    let linker_script_path_str = linker_script_path.to_str().unwrap();

    println!("cargo:rustc-link-arg=-T{}", linker_script_path_str);
    println!("cargo:rerun-if-changed={}", linker_script_path_str);

    let disk_img_path = current_dir.join("../disk.img");
    make_fs(disk_img_path);
}

// TODO: create an actual file system and fill it with files
const FS_SIZE: usize = 10 * 1024 * 1024;
fn make_fs(path: PathBuf) {
    let mut img_file = fs::File::create(path).unwrap();

    for _byte_num in 0..FS_SIZE {
        img_file.write_all('\0'.to_string().as_bytes()).unwrap();
    }
}
