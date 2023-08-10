use core::alloc::GlobalAlloc;
use core::slice;

use crate::memory::linked_list_allocator::LinkedListAllocator;
use crate::memory::phys::{alloc_block, PhysicalPageBlock};
use crate::spinlock::Spinlock;

#[global_allocator]
static mut ALLOCATOR: Allocator = Allocator::new();

const KERNEL_HEAP_PAGES: usize = 1024;
pub fn init() {
    let block = alloc_block(KERNEL_HEAP_PAGES).expect("could not allocate pages for kernel heap");
    get_allocator().init(block);
}

fn get_allocator() -> &'static mut Allocator {
    unsafe { &mut ALLOCATOR }
}

struct Allocator {
    locked_allocator: Spinlock<LinkedListAllocator>,
}
impl Allocator {
    const fn new() -> Self {
        Allocator {
            locked_allocator: Spinlock::new(LinkedListAllocator::empty()),
        }
    }

    fn init(&mut self, block: PhysicalPageBlock) {
        let heap_start = block.addr();
        let heap_end = block.end_addr();

        self.locked_allocator.lock().init(heap_start, heap_end);
    }
}
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        println!("global allocating");
        let mut allocator = self.locked_allocator.lock();
        let slice = allocator.alloc(layout).expect("could not allocate");
        slice.as_mut_ptr()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: core::alloc::Layout) {
        println!("global freeing");
        let mut allocator = self.locked_allocator.lock();
        let slice = slice::from_raw_parts_mut(ptr, layout.size());
        allocator.free(slice, layout)
    }
}
