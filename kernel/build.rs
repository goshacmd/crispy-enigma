#![feature(new_zeroed_alloc)]

use std::{env, fs};

use rrosfs::{mkfs, InMemoryBlockDev};

macro_rules! aw {
    ($e:expr) => {
        tokio_test::block_on($e)
    };
}

const DISK_SIZE: usize = 10 * 1024 * 1024;

fn main() {
    let current_dir = env::current_dir().unwrap();
    let linker_script_path = current_dir.join("src/arch/virt.lds");
    let linker_script_path_str = linker_script_path.to_str().unwrap();

    println!("cargo:rustc-link-arg=-T{}", linker_script_path_str);
    println!("cargo:rerun-if-changed={}", linker_script_path_str);

    let buf = Box::<[u8; DISK_SIZE]>::new_zeroed();
    let mut buf = unsafe { buf.assume_init() };
    let mut dev = InMemoryBlockDev::new(&mut *buf);

    aw! {
        async {
            mkfs(&mut dev).await;
        }
    }

    let disk_img_path = current_dir.join("../disk.img");
    fs::write(disk_img_path, &*buf).unwrap();
}
