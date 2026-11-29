//! Kernel's physical memory allocator singleton and associated functions
// TODO: heap allocator based on Allocator so that kernel can use the heap for its internal needs, too?

use crate::arch::PAGE_SIZE;
use crate::platform::QemuVirtMachine::{heap_end, heap_start};
use crate::share::Global;

use super::address::PhysicalAddress;
pub use super::physical_page_allocator::{
    AllocationError, PhysicalPage, PhysicalPageAllocator, PhysicalPageBlock,
};

static PHYSICAL_PAGE_ALLOCATOR: Global<PhysicalPageAllocator> = Global::new(
    "page allocator already initialized",
    "page allocator not initialized",
);

fn get_allocator() -> &'static PhysicalPageAllocator {
    PHYSICAL_PAGE_ALLOCATOR.get()
}

/// Allocates a single 4096-byte page
pub fn alloc() -> Result<PhysicalPage, AllocationError> {
    get_allocator().alloc_page(false)
}

pub fn alloc_block(count: usize) -> Result<PhysicalPageBlock, AllocationError> {
    get_allocator().alloc_consecutive(count, false)
}

/// Allocates a single 4096-byte page and zeros its contents
pub fn zalloc() -> Result<PhysicalPage, AllocationError> {
    get_allocator().alloc_page(true)
}

pub fn zalloc_block(count: usize) -> Result<PhysicalPageBlock, AllocationError> {
    get_allocator().alloc_consecutive(count, true)
}

/// Frees a page
pub fn free(page: PhysicalPage) {
    get_allocator().free_page(page);
}

pub struct Stats {
    pub num_pages: usize,
    pub allocated_pages: usize,
    pub phys_start: PhysicalAddress,
    pub phys_end: PhysicalAddress,
}
/// Exposes some stats about current allocator
pub fn stats() -> Stats {
    let alloc = get_allocator();
    Stats {
        num_pages: alloc.num_pages(),
        allocated_pages: alloc.allocated_count(),
        phys_start: alloc.base_addr,
        phys_end: alloc.end_addr,
    }
}

pub fn init() {
    assert!(PAGE_SIZE == 4096, "kmem: unsupported machine page size");

    let mut allocator = PhysicalPageAllocator::empty();
    // TODO: use `ram_size` instead
    if let Err(err) = allocator.init(heap_start(), heap_end()) {
        panic!("kmem: {}", err);
    }
    PHYSICAL_PAGE_ALLOCATOR.init(allocator);
}

/// Dev helper
pub fn print_debug_info() {
    let _allocator = get_allocator();
    let stats = stats();

    let available_pages = stats.num_pages - stats.allocated_pages;
    let page_size = PAGE_SIZE;

    println!(
        "\nkmem stats:\nphysical memory {:#x} -> {:#x}\nallocated: {:>6} pages  ({:>10} bytes)\navailable: {:>6} pages  ({:>10} bytes)\ntotal:     {:>6} pages  ({:>10} bytes)\n",
        stats.phys_start,
        stats.phys_end,
        stats.allocated_pages,
        stats.allocated_pages * page_size,
        available_pages,
        available_pages * page_size,
        stats.num_pages,
        stats.num_pages * page_size,
    );
}
