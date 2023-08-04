//! Physical memory allocator

use super::Address;
use super::PAGE_SIZE;
use crate::spinlock::Spinlock;
use core::ptr;

#[derive(Copy, Clone, Debug)]
pub enum AllocationError {
    NoMoreMemory,
}

/// Allocates 4K pages in the provided heap range, used by the kernel to service virtual memory and its other needs
pub struct PhysicalPageAllocator {
    /// Range of physical memory that this allocator can exercise control over and give pages from
    pub base_addr: Address,
    pub end_addr: Address,
    /// We don't want multiple kernel harts to be allocating pages simultaneously
    lock: Spinlock,
    /// Track which pages are free, using a linked list.
    ///
    /// Heap memory is divided into equally-sized pages. The allocator keeps track of free pages by
    /// reinterpreting page memory as free list entry, thereby reducing the memory necessary to maintain this structure.
    /// Since a page can only be in free list if it's unused, it's fine to interpret that memory some other way.
    /// Thus, the only footprint of FreeList are its capacity field and its `head` pointer
    freelist: FreeList, // TODO: mutex/lock around free list specifically, not for allocator itself
}
impl PhysicalPageAllocator {
    /// Initializes an empty allocator. You should call `init` before actually using it
    pub const fn empty() -> Self {
        PhysicalPageAllocator {
            base_addr: Address(0),
            end_addr: Address(0),
            lock: Spinlock::new(),
            freelist: FreeList::new(),
        }
    }

    /// Initializes PhysicalPageAllocator and adds all pages from mem start to mem end to the free list so that they can be allocated.
    /// Returns Err(msg) if the base or end address are not properly aligned
    pub fn init(&mut self, heap_start: Address, heap_end: Address) -> Result<(), &str> {
        assert!(
            core::mem::size_of::<RawPage>() == PAGE_SIZE,
            "page size is not what it was expected"
        );

        if !heap_start.is_aligned(PAGE_SIZE) {
            return Err("base addr is not aligned");
        }
        if !heap_end.is_aligned(PAGE_SIZE) {
            return Err("end addr is not aligned");
        }

        self.base_addr = heap_start;
        self.end_addr = heap_end;

        for (_page_idx, page_start_ptr) in
            PhysicalPageAllocator::all_pages(self.base_addr.as_byte_ptr_mut(), self.num_pages())
        {
            let page = PhysicalPage::from_memory_start_ptr(page_start_ptr);
            self.free_page(page);
        }

        Ok(())
    }

    /// Iterator of all pages within heap memory. Implemented as a static method with explicit arguments
    /// instead of as a method in order to avoid compiler errors about simultaneous immutable and mutable reference use.
    fn all_pages<'a>(
        base_addr_ptr: *mut u8,
        num_pages: usize,
    ) -> impl Iterator<Item = (usize, *mut u8)> {
        let first_page_ptr = base_addr_ptr.cast::<RawPage>();
        let all_pages = (0..num_pages).map(move |page_idx| {
            let page_start_ptr = unsafe { first_page_ptr.add(page_idx).cast::<u8>() };
            return (page_idx, page_start_ptr);
        });

        let iter = core::iter::IntoIterator::into_iter(all_pages);
        return iter;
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
            || page.ptr_end().cast::<u8>() > self.end_addr.as_byte_ptr_mut()
    }

    /// Free a page indentified at passed reference. This reference is normally obtained from `alloc`.
    // TODO: change signature to accept ownership over a page instead of borrowing
    pub fn free_page(&mut self, mut page: PhysicalPage) {
        if self.is_page_within_allocator_bounds(&mut page) {
            panic!("cannot free a page outside of physical memory bounds");
        }

        page.fill_with_junk(1);

        self.lock.acquire();

        let fl_entry_ref = page.as_freelist_entry_ref();
        self.freelist.prepend(fl_entry_ref);

        self.lock.release();
    }

    /// Allocate a new 4096-byte page
    pub fn alloc_page(&mut self) -> Result<PhysicalPage, AllocationError> {
        self.lock.acquire();

        let alloc_result = match self.freelist.pop_head() {
            Some(fl_entry) => {
                let mut page = fl_entry.as_physical_page();
                page.fill_with_junk(5);
                Ok(page)
            }
            None => Err(AllocationError::NoMoreMemory),
        };

        self.lock.release();

        alloc_result
    }

    /// Get number of available pages
    #[inline]
    pub fn available_count(&self) -> usize {
        self.freelist.len
    }

    /// Get number of allocated pages
    #[inline]
    pub fn allocated_count(&self) -> usize {
        self.num_pages() - self.available_count()
    }
}

struct FreeList {
    len: usize,
    head: *mut FreeListEntry,
}
impl FreeList {
    /// Construct an empty list
    pub const fn new() -> FreeList {
        FreeList {
            len: 0,
            head: ptr::null_mut(),
        }
    }

    /// Checks if the list is empty, as indicated by the potentially-null head pointer
    fn is_empty(&self) -> bool {
        self.head.is_null()
    }

    /// Adds `entry` to the front of free list, sets `entry.next` to previous `head`
    fn prepend(&mut self, entry: &mut FreeListEntry) {
        self.len += 1;
        entry.next = self.head;
        self.head = entry.as_ptr_mut();
    }

    /// moves `head` to `head.next`, returns `Some(prevHead)`
    /// or `None` if the list was empty
    /// used when allocating pages from the free list
    fn pop_head(&mut self) -> Option<&mut FreeListEntry> {
        if self.is_empty() {
            return None;
        }

        self.len -= 1;
        let old_head = unsafe { self.head.as_mut() }.unwrap();
        self.head = old_head.next;

        return Some(old_head);
    }
}

struct FreeListEntry {
    next: *mut Self,
}
impl FreeListEntry {
    fn as_ptr_mut(&mut self) -> *mut Self {
        self as *mut Self
    }

    /// Grabs a reference to the next item
    fn next_entry(&mut self) -> Option<&mut Self> {
        unsafe { self.next.as_mut() }
    }

    fn as_physical_page(&mut self) -> PhysicalPage {
        PhysicalPage::from_memory_start_ptr(self.as_ptr_mut().cast::<u8>())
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

    /// Fill each byte of the page with the passed-in junk value
    /// use e.g. when allocating/freeing
    fn fill_with_junk(&mut self, junk: u8) {
        unsafe { self.ptr_start().write_bytes(junk, 1) };
    }

    /// Fills each byte of the page with 0
    pub fn zero(&mut self) {
        unsafe { self.ptr_start().write_bytes(0, 1) };
    }

    fn ptr_start(&mut self) -> *mut RawPage {
        self.mem_ptr
    }

    fn ptr_end(&mut self) -> *mut RawPage {
        unsafe { self.ptr_start().add(1) }
    }

    pub fn as_byte_ptr_mut(&mut self) -> *mut u8 {
        self.ptr_start().cast::<u8>()
    }

    /// Returns physical memory address as a number
    pub fn addr(&self) -> Address {
        Address(self.mem_ptr as usize)
    }

    /// Returns a pointer to the start of the page cast to FreeListEntry
    fn as_freelist_entry_ptr(&mut self) -> *mut FreeListEntry {
        self.ptr_start().cast::<FreeListEntry>()
    }

    /// Returns FreeListEntry beginning at start of the page
    fn as_freelist_entry_ref(&mut self) -> &mut FreeListEntry {
        unsafe { self.as_freelist_entry_ptr().as_mut().unwrap() }
    }
}
