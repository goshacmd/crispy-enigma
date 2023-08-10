use core::mem::size_of;
use core::ptr;
use core::slice;

use super::PhysicalAddress;
use crate::spinlock::Spinlock;

#[derive(Copy, Clone, Debug)]
pub enum AllocationError {
    NotEnoughMemory,
}

// TODO: allow allocating with a specified alignment (requried to be able to use as global allocator in rust)
// TODO: attempt to defragment on failed allocation?
// might be easier if the linked list is sorted

pub struct LinkedListAllocator {
    /// Range of physical memory that this allocator can exercise control over
    base_addr: PhysicalAddress,
    end_addr: PhysicalAddress,
    /// Linked list that tracks free segments of memory.
    /// Linked list entries are not stored separaretly; instead, free list entries are just reinterpretations of unused memory.
    /// Thus, the only overhead of the free list structure is its pointer to the first entry and its free bytes field.
    ///
    /// The list is wrapped into a lock to avoid races.
    freelist: Spinlock<FreeList>,
}
impl LinkedListAllocator {
    /// Initializes an empty allocator. You should call `init` before actually using it
    pub const fn empty() -> Self {
        LinkedListAllocator {
            base_addr: PhysicalAddress::new(0),
            end_addr: PhysicalAddress::new(0),
            freelist: Spinlock::new(FreeList::new()),
        }
    }

    /// Initializes the allocator
    pub fn init(&mut self, base_addr: PhysicalAddress, end_addr: PhysicalAddress) {
        self.base_addr = base_addr;
        self.end_addr = end_addr;

        let entry_start_ptr = self.base_addr.as_byte_ptr_mut();
        let size = self.end_addr - self.base_addr;
        let chunk = unsafe { slice::from_raw_parts_mut(entry_start_ptr, size) };
        self.free(chunk);
    }

    pub fn get_free_byte_count(&self) -> usize {
        self.freelist.lock().free_bytes
    }

    /// Request some memory
    pub fn alloc(&mut self, size: usize) -> Result<&mut [u8], AllocationError> {
        // if requested size is smaller than min_size, round up to min_size
        let mut actual_size = size;
        if actual_size < min_size() {
            actual_size = min_size();
        }

        if let Some(entry_ptr) = self.freelist.lock().pop_first_fit(actual_size) {
            let start_ptr = entry_ptr.cast::<u8>();
            let chunk = unsafe { slice::from_raw_parts_mut(start_ptr, size) };
            // fill with junk
            unsafe {
                chunk.as_mut_ptr().write_bytes(1, chunk.len());
            }

            Ok(chunk)
        } else {
            Err(AllocationError::NotEnoughMemory)
        }
    }

    /// Frees a previously allocated chunk of memory and puts it back on the free list.
    /// The passed in chunk must have been previously allocated using `alloc`.
    /// (The only exception is when allocator initializes and adds all heap memory to free list.)
    pub fn free(&mut self, chunk: &mut [u8]) {
        let mut actual_size = chunk.len();
        if actual_size < min_size() {
            actual_size = min_size();
        }

        // fill with junk
        unsafe {
            chunk.as_mut_ptr().write_bytes(5, chunk.len());
        }

        let entry_ptr = chunk.as_mut_ptr().cast::<Hole>();
        unsafe {
            (*entry_ptr).size = actual_size;
        }
        self.freelist.lock().push(entry_ptr);
    }
}

struct FreeList {
    free_bytes: usize,
    head: *mut Hole,
}
impl FreeList {
    const fn new() -> Self {
        FreeList {
            free_bytes: 0,
            head: ptr::null_mut(),
        }
    }

    fn push(&mut self, entry_ptr: *mut Hole) {
        let size;
        unsafe {
            size = (*entry_ptr).size;
            (*entry_ptr).next = self.head;
        }
        assert!(size >= min_size(), "hole too small to add to free list");
        self.head = entry_ptr;
        self.free_bytes += size;
    }

    /// Finds a chunk so that its size is exactly equal to `size`, or is greater than `size + size_of::<Hole>()`
    /// (so that it can be split and the remainder put back onto the list).
    /// Returns a pointer to the now-free chunk and removes it from free list
    fn pop_first_fit(&mut self, size: usize) -> Option<*mut Hole> {
        assert!(size >= min_size(), "size too small to get from free list");
        let mut prev_entry: *mut Hole = ptr::null_mut();
        let mut current_entry: *mut Hole = self.head;
        while !current_entry.is_null() {
            let chunk_size = unsafe { (*current_entry).size };
            if chunk_size == size {
                // remove (make previous entry point to the next of current entry)
                unsafe {
                    let next = (*current_entry).next;
                    if prev_entry.is_null() {
                        self.head = next;
                    } else {
                        (*prev_entry).next = next;
                    }
                }
                self.free_bytes -= size;
                return Some(current_entry);
            } else if chunk_size > (size + size_of::<Hole>()) {
                // split (make previous entry point to the remainder of the current entry after using up `size`)
                unsafe {
                    let remainder_size = (*current_entry).size - size;
                    let remainder_entry = current_entry.cast::<u8>().add(size).cast::<Hole>();
                    (*remainder_entry).size = remainder_size;
                    (*remainder_entry).next = (*current_entry).next;

                    (*current_entry).size = size;

                    let next = remainder_entry;
                    if prev_entry.is_null() {
                        self.head = next;
                    } else {
                        (*prev_entry).next = next;
                    }
                }
                self.free_bytes -= size;
                return Some(current_entry);
            }
            // move on to the next item
            prev_entry = current_entry;
            current_entry = unsafe { (*current_entry).next };
        }
        None
    }
}

#[inline]
fn min_size() -> usize {
    size_of::<Hole>()
}

struct Hole {
    // size including this entry/head
    size: usize,
    next: *mut Self,
}
impl Hole {}
