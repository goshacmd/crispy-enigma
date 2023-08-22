use std::env;

fn main() {
    let current_dir = env::current_dir().unwrap();
    let linker_script_path = current_dir.join("src/virt.lds");
    let linker_script_path_str = linker_script_path.to_str().unwrap();

    println!("cargo:rustc-link-arg=-T{}", linker_script_path_str);
    println!("cargo:rerun-if-changed={}", linker_script_path_str);
}
