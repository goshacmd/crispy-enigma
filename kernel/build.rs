use std::{env, fs};

use rrosfs::{mkfs, InMemoryBlockDev};

macro_rules! aw {
    ($e:expr) => {
        tokio_test::block_on($e)
    };
}

// FIXME: for some reason, setting this to >= 8Mb causes build to segfault with: signal: 11, SIGSEGV: invalid memory reference
const DISK_SIZE: usize = 5 * 1024 * 1024;

fn main() {
    let current_dir = env::current_dir().unwrap();
    let linker_script_path = current_dir.join("src/virt.lds");
    let linker_script_path_str = linker_script_path.to_str().unwrap();

    println!("cargo:rustc-link-arg=-T{}", linker_script_path_str);
    println!("cargo:rerun-if-changed={}", linker_script_path_str);

    let mut buf: [u8; DISK_SIZE] = [0; DISK_SIZE];
    let mut dev = InMemoryBlockDev::new(&mut buf);

    aw! {
        async {
            mkfs(&mut dev).await;
        }
    }

    let disk_img_path = current_dir.join("../disk.img");
    fs::write(disk_img_path, &buf).unwrap();
}
