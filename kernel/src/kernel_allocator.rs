use crate::allocator::{LinkedListAllocator, LockedHeapAllocator};
use crate::memory::phys::alloc_block;

#[global_allocator]
static ALLOCATOR: LockedHeapAllocator<LinkedListAllocator> =
    LockedHeapAllocator::empty(LinkedListAllocator::empty());

const KERNEL_HEAP_PAGES: usize = 1024;
pub fn init() {
    let block = alloc_block(KERNEL_HEAP_PAGES).expect("could not allocate pages for kernel heap");
    let heap_start = block.addr();
    let heap_end = block.end_addr();
    ALLOCATOR.lock().init(heap_start, heap_end);
}
