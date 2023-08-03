fn main() {
    println!("cargo:rustc-link-arg=-T./src/virt.lds");
    println!("cargo:rerun-if-changed=./src/virt.lds");
}
