//! Physical memory page allocator

use core::alloc::Layout;
use core::slice;

use super::{PhysicalAddress, PPN};
use crate::allocator::LinkedListAllocator;
use crate::arch::PAGE_SIZE;
use crate::spinlock::Spinlock;

#[derive(Copy, Clone, Debug)]
pub enum AllocationError {
    NoMoreMemory,
}

// TODO: should i use a bitmap to mark pages as allocated instead of a linked list allocator, maybe?
//       downside: uses memory for its recordkeeping & slower free page lookups

/// Allocates 4K pages in the provided heap range, used by the kernel to service virtual memory and its other needs
pub struct PhysicalPageAllocator {
    /// Range of physical memory that this allocator can exercise control over and give pages from
    pub base_addr: PhysicalAddress,
    pub end_addr: PhysicalAddress,

    /// Page allocator is just a wrapper over a linked list allocator of arbitrarily-sized chunks.
    /// Wrapped into a spinlock to avoid races
    inner_allocator: Spinlock<LinkedListAllocator>,
}
impl PhysicalPageAllocator {
    /// Initializes an empty allocator. You should call `init` before actually using it
    pub const fn empty() -> Self {
        PhysicalPageAllocator {
            base_addr: PhysicalAddress::new(0),
            end_addr: PhysicalAddress::new(0),
            inner_allocator: Spinlock::new(LinkedListAllocator::empty(), "linked list allocator"),
        }
    }

    /// Initializes PhysicalPageAllocator and adds all pages from mem start to mem end to the free list so that they can be allocated.
    /// Returns Err(msg) if the base or end address are not properly aligned
    pub fn init(
        &mut self,
        heap_start: PhysicalAddress,
        heap_end: PhysicalAddress,
    ) -> Result<(), &str> {
        assert!(
            core::mem::size_of::<RawPage>() == PAGE_SIZE,
            "page size is not what it was expected"
        );

        if !heap_start.is_page_aligned() {
            return Err("base addr is not aligned");
        }
        if !heap_end.is_page_aligned() {
            return Err("end addr is not aligned");
        }

        self.base_addr = heap_start;
        self.end_addr = heap_end;
        self.inner_allocator.lock().init(heap_start, heap_end);

        Ok(())
    }

    #[inline]
    pub fn num_pages(&self) -> usize {
        let heap_size_in_bytes = self.end_addr - self.base_addr;
        heap_size_in_bytes / PAGE_SIZE
    }

    /// Points to the start of the first page
    fn first_page_ptr(&self) -> *mut RawPage {
        self.base_addr.as_byte_ptr_mut().cast::<RawPage>()
    }

    /// Points to the end (not start) of the last page. Should not be used to write to it directly as that would write beyond last page boundary
    fn last_page_end_ptr(&self) -> *mut RawPage {
        self.end_addr.as_byte_ptr_mut().cast::<RawPage>()
    }

    /// Checks if the passed in page is within the [start; end] bounds of this allocator
    fn is_page_within_allocator_bounds(&self, page: &mut PhysicalPage) -> bool {
        page.ptr_start().cast::<u8>() < self.base_addr.as_byte_ptr_mut()
            || page.ptr_end_excl().cast::<u8>() > self.end_addr.as_byte_ptr_mut()
    }

    /// Free a page indentified at passed reference. This reference is normally obtained from `alloc`.
    pub fn free_page(&self, mut page: PhysicalPage) {
        if self.is_page_within_allocator_bounds(&mut page) {
            panic!("cannot free a page outside of physical memory bounds");
        }

        let layout = unsafe { Layout::from_size_align_unchecked(1 * PAGE_SIZE, PAGE_SIZE) };
        self.inner_allocator
            .lock()
            .free_chunk(page.as_mem_slice(), layout);
    }

    /// Allocate a new 4096-byte page
    pub fn alloc_page(&self, zero: bool) -> Result<PhysicalPage, AllocationError> {
        // TODO: maybe shortcut implementation by calling `alloc_consecutive` with count=1
        let layout = unsafe { Layout::from_size_align_unchecked(1 * PAGE_SIZE, PAGE_SIZE) };
        let alloc_result = match self.inner_allocator.lock().alloc_chunk(layout) {
            Ok(mem_slice) => {
                let mut page = PhysicalPage::from_memory_slice(mem_slice);
                if zero {
                    page.zero()
                } else {
                    page.fill_with_junk(5);
                }
                Ok(page)
            }
            Err(_) => Err(AllocationError::NoMoreMemory),
        };

        alloc_result
    }

    /// Allocate N consecutive 4096-byte pages
    pub fn alloc_consecutive(
        &self,
        count: usize,
        zero: bool,
    ) -> Result<PhysicalPageBlock, AllocationError> {
        let layout = unsafe { Layout::from_size_align_unchecked(count * PAGE_SIZE, PAGE_SIZE) };
        let alloc_result = match self.inner_allocator.lock().alloc_chunk(layout) {
            Ok(mem_slice) => {
                let mut first_page = PhysicalPage::from_memory_slice(mem_slice);
                let mut block = PhysicalPageBlock { first_page, count };
                if zero {
                    block.zero();
                } else {
                    block.fill_with_junk(5);
                }
                Ok(block)
            }
            Err(_) => Err(AllocationError::NoMoreMemory),
        };

        alloc_result
    }

    /// Get number of available pages
    #[inline]
    pub fn available_count(&self) -> usize {
        self.inner_allocator.lock().get_free_byte_count() / PAGE_SIZE
    }

    /// Get number of allocated pages
    #[inline]
    pub fn allocated_count(&self) -> usize {
        self.num_pages() - self.available_count()
    }
}

// FIXME: rework this?
pub struct PhysicalPageBlock {
    first_page: PhysicalPage,
    count: usize,
}
impl PhysicalPageBlock {
    fn ptr_start(&self) -> *mut RawPage {
        self.first_page.ptr_start()
    }

    fn ptr_end(&self) -> *mut u8 {
        unsafe { self.first_page.ptr_start().add(self.count).cast::<u8>() }
    }

    pub fn addr(&self) -> PhysicalAddress {
        PhysicalAddress::new(self.ptr_start() as usize)
    }

    pub fn end_addr(&self) -> PhysicalAddress {
        PhysicalAddress::new(self.ptr_end() as usize)
    }

    fn zero(&mut self) {
        unsafe {
            self.ptr_start().write_bytes(0, self.count);
        }
    }

    fn fill_with_junk(&mut self, junk: u8) {
        unsafe {
            self.ptr_start().write_bytes(junk, self.count);
        }
    }
}

type RawPage = [u8; PAGE_SIZE];

/// Represents a single physical page as a block of 4096 bytes
#[repr(transparent)]
pub struct PhysicalPage {
    mem_ptr: *mut RawPage,
}
impl PhysicalPage {
    // TODO: really should not be public
    pub fn from_memory_start_ptr(ptr: *mut u8) -> PhysicalPage {
        PhysicalPage {
            mem_ptr: ptr.cast::<RawPage>(),
        }
    }

    fn from_memory_slice(mem_slice: &mut [u8]) -> PhysicalPage {
        PhysicalPage {
            mem_ptr: mem_slice.as_mut_ptr().cast::<RawPage>(),
        }
    }

    fn as_mem_slice(&mut self) -> &mut [u8] {
        unsafe { slice::from_raw_parts_mut(self.mem_ptr.cast::<u8>(), PAGE_SIZE) }
    }

    /// Fill each byte of the page with the passed-in junk value
    /// use e.g. when allocating/freeing
    fn fill_with_junk(&mut self, junk: u8) {
        unsafe { self.ptr_start().write_bytes(junk, 1) };
    }

    /// Fills each byte of the page with 0
    pub fn zero(&mut self) {
        unsafe { self.ptr_start().write_bytes(0, 1) };
    }

    fn ptr_start(&self) -> *mut RawPage {
        self.mem_ptr
    }

    fn ptr_end_incl(&self) -> *mut u8 {
        unsafe { self.ptr_start().add(1).cast::<u8>().sub(1) }
    }

    fn ptr_end_excl(&self) -> *mut u8 {
        unsafe { self.ptr_start().add(1).cast::<u8>() }
    }

    pub fn as_byte_ptr_mut(&self) -> *mut u8 {
        self.ptr_start().cast::<u8>()
    }

    /// Returns physical memory address of the start of the physical page
    pub fn addr(&self) -> PhysicalAddress {
        PhysicalAddress::new(self.mem_ptr as usize)
    }

    pub fn end_addr_incl(&self) -> PhysicalAddress {
        PhysicalAddress::new(self.ptr_end_incl() as usize)
    }

    pub fn end_addr_excl(&self) -> PhysicalAddress {
        PhysicalAddress::new(self.ptr_end_excl() as usize)
    }

    pub fn ppn(&self) -> PPN {
        self.addr().ppn()
    }
}
