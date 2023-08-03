//! Physical memory allocator
//! for use inside the kernel

use crate::platform::QemuVirtMachine::{HEAP_END, HEAP_START, PAGE_SIZE};
use crate::spinlock::Spinlock;
use crate::util::Address;
use core::{mem::MaybeUninit, ptr};

/// Actually a smaller number under current QEMU configuration.
/// This overshoots so that we can allocate enough memory on the stack for any allocator bookkeeping,
/// and it can check actual (dynamically calculated) size of the heap.
const MAX_PAGES: usize = 131072;

/// Assumes physical mem boundaries are page_size-aligned already
#[must_use]
pub fn init() {
    assert!(
        core::mem::size_of::<PhysicalPage>() == PAGE_SIZE,
        "kmem: page size is not what it was expected"
    );

    let mut kmem = Allocator::new_and_init();
    unsafe { ALLOCATOR.write(kmem) };
}

/// Allocate a 4096-page
pub fn alloc() -> Result<&'static mut PhysicalPage, AllocationError> {
    get_allocator().alloc_page()
}

/// Free a previously allocated page
pub fn free(page: &mut PhysicalPage) {
    get_allocator().free_page(page);
}

pub struct Stats {
    pub num_pages: usize,
    pub allocated_pages: usize,
    pub phys_start: Address,
    pub phys_end: Address,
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

static mut ALLOCATOR: MaybeUninit<Allocator> = MaybeUninit::uninit();
#[inline]
fn get_allocator() -> &'static mut Allocator {
    unsafe { ALLOCATOR.assume_init_mut() }
}

#[derive(Copy, Clone, Debug)]
pub enum AllocationError {
    NoMoreMemory,
}

// TODO: heap allocator based on Allocator so that kernel can use the heap for its internal needs, too?

/// Representation of kernel memory, meant to be used as a singleton
///
/// Kernel memory entire physical memory (sans kernel stack),
/// and can be used for both virtual memory, etc
struct Allocator {
    /// Range of physical memory that this allocator can exercise control over and give pages from
    base_addr: Address,
    end_addr: Address,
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
impl Allocator {
    /// Initializes Kmem and adds all pages from mem start to mem end to the free list so that they can be allocated.
    /// Panics if base or end address are not properly aligned
    fn new_and_init() -> Allocator {
        let base_addr = HEAP_START();
        let end_addr = HEAP_END();
        if !base_addr.is_aligned(PAGE_SIZE) {
            panic!("kmem: base addr is not aligned");
        }
        if !end_addr.is_aligned(PAGE_SIZE) {
            panic!("kmem: end addr is not aligned");
        }

        let mut kmem = Allocator {
            base_addr,
            end_addr,
            lock: Spinlock::new(),
            freelist: FreeList::new(),
        };

        kmem.init();
        kmem
    }

    /// Iterates through all pages and adds them to free list
    fn init(&mut self) {
        for (_page_idx, page_ref) in Allocator::all_pages(self.first_page_ptr(), self.num_pages()) {
            self.free_page(page_ref);
        }
    }

    /// Iterator of all pages within heap memory. Implemented as a static method with explicit arguments
    /// instead of as a method in order to avoid compiler errors about simultaneous immutable and mutable reference use.
    fn all_pages<'a>(
        first_page_ptr: *mut PhysicalPage,
        num_pages: usize,
    ) -> impl Iterator<Item = (usize, &'a mut PhysicalPage)> {
        let all_pages = (0..num_pages).map(move |page_idx| {
            let page_ptr = unsafe { first_page_ptr.add(page_idx) };
            let page_ref = unsafe { page_ptr.as_mut().unwrap() };
            return (page_idx, page_ref);
        });

        let iter = core::iter::IntoIterator::into_iter(all_pages);
        return iter;
    }

    #[inline]
    fn num_pages(&self) -> usize {
        let heap_size_in_bytes = self.end_addr - self.base_addr;
        heap_size_in_bytes / PAGE_SIZE
    }

    /// Points to the start of the first page
    fn first_page_ptr(&self) -> *mut PhysicalPage {
        self.base_addr.as_byte_ptr_mut().cast::<PhysicalPage>()
    }

    /// Points to the end (not start) of the last page. Should not be used to write to it directly as that would write beyond last page boundary
    fn last_page_end_ptr(&self) -> *mut PhysicalPage {
        self.end_addr.as_byte_ptr_mut().cast::<PhysicalPage>()
    }

    /// Free a page indentified at passed reference. This reference is normally obtained from `alloc`.
    fn free_page(&mut self, page_ref: &mut PhysicalPage) {
        if page_ref.ptr_start() < self.first_page_ptr()
            || page_ref.ptr_end() > self.last_page_end_ptr()
        {
            panic!("cannot free a page outside of physical memory bounds");
        }

        page_ref.fill_with_junk(1);

        self.lock.acquire();

        let fl_entry_ref = page_ref.as_freelist_entry_ref();
        self.freelist.prepend(fl_entry_ref);

        self.lock.release();
    }

    /// Allocate a new 4096-byte page
    fn alloc_page(&mut self) -> Result<&mut PhysicalPage, AllocationError> {
        self.lock.acquire();

        let alloc_result = match self.freelist.pop_head() {
            Some(fl_entry_ref) => {
                let page_ref = fl_entry_ref.as_page_ref();
                page_ref.fill_with_junk(5);
                Ok(page_ref)
            }
            None => Err(AllocationError::NoMoreMemory),
        };

        self.lock.release();

        alloc_result
    }

    /// Get number of available pages
    #[inline]
    fn available_count(&self) -> usize {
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
    pub fn new() -> FreeList {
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

    /// Converts FreeListEntry into a PhysicalPage pointer
    fn as_page_ptr(&mut self) -> *mut PhysicalPage {
        self.as_ptr_mut().cast::<PhysicalPage>()
    }

    /// Converts FreeListEntry into a PhysicalPage reference
    fn as_page_ref(&mut self) -> &mut PhysicalPage {
        unsafe { self.as_page_ptr().as_mut().unwrap() }
    }
}

/// Represents a single physical page as a block of 4096 bytes
#[repr(C)]
pub struct PhysicalPage {
    bytes: [u8; PAGE_SIZE],
}
impl PhysicalPage {
    /// Fill each byte of the page with the passed-in junk value
    /// use e.g. when allocating/freeing
    fn fill_with_junk(&mut self, junk: u8) {
        unsafe { self.ptr_start().write_bytes(junk, 1) };
    }

    /// Fills each byte of the page with 0
    pub fn zero(&mut self) {
        unsafe { self.ptr_start().write_bytes(0, 1) };
    }

    fn ptr_start(&mut self) -> *mut Self {
        self as *mut Self
    }

    fn ptr_end(&mut self) -> *mut Self {
        unsafe { self.ptr_start().add(1) }
    }

    pub fn as_byte_ptr_mut(&mut self) -> *mut u8 {
        self.ptr_start().cast::<u8>()
    }

    /// Returns physical memory address as a number
    pub fn addr(&self) -> Address {
        Address((self as *const Self) as usize)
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

/// Dev helper
pub fn print_debug_info() {
    let allocator = get_allocator();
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
