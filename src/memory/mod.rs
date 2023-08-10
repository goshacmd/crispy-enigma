mod address;
pub mod linked_list_allocator;
mod paging;
pub mod phys;
mod physical_page_allocator;
pub mod vm;

pub const PAGE_SIZE: usize = 4096;

pub use address::{PhysicalAddress, VirtualAddress, PPN, VPN};
