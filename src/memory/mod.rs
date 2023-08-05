mod address;
pub mod phys;
mod physical_page_allocator;
pub mod vm;

const PAGE_SIZE: usize = 4096;

pub use address::{Address, PhysicalAddress, VirtualAddress, PPN, VPN};
