use core::alloc::{GlobalAlloc, Layout};
use core::mem::size_of;
use core::ptr;
use core::slice;

use crate::memory::PhysicalAddress;

use super::locked_heap_allocator::LockedHeapAllocator;

#[derive(Copy, Clone, Debug)]
pub enum AllocationError {
    NotEnoughMemory,
}

// TODO: refactor this?
// TODO: allow allocating with a specified alignment (requried to be able to use as global allocator in rust)
// TODO: attempt to defragment on failed allocation?
// might be easier if the linked list is sorted

/// It is up to consumers of this allocator to synchronize access
pub struct LinkedListAllocator {
    /// Range of physical memory that this allocator can exercise control over
    base_addr: PhysicalAddress,
    end_addr: PhysicalAddress,
    /// Linked list that tracks free segments of memory.
    /// Linked list entries are not stored separaretly; instead, free list entries are just reinterpretations of unused memory.
    /// Thus, the only overhead of the free list structure is its pointer to the first entry and its free bytes field.
    freelist: FreeList,
}
impl LinkedListAllocator {
    /// Initializes an empty allocator. You should call `init` before actually using it
    pub const fn empty() -> Self {
        LinkedListAllocator {
            base_addr: PhysicalAddress::new(0),
            end_addr: PhysicalAddress::new(0),
            freelist: FreeList::new(),
        }
    }

    /// Initializes the allocator
    pub fn init(&mut self, base_addr: PhysicalAddress, end_addr: PhysicalAddress) {
        self.base_addr = base_addr;
        self.end_addr = end_addr;

        let entry_start_ptr = self.base_addr.as_byte_ptr_mut();
        let size = self.end_addr - self.base_addr;
        let chunk = unsafe { slice::from_raw_parts_mut(entry_start_ptr, size) };
        self.free_chunk(chunk, unsafe { Layout::from_size_align_unchecked(size, 2) });
    }

    pub fn get_free_byte_count(&self) -> usize {
        self.freelist.free_bytes
    }

    /// Request some memory
    pub fn alloc_chunk(&mut self, layout: Layout) -> Result<&mut [u8], AllocationError> {
        let aligned_layout = align_layout(layout);

        if let Some(entry_ptr) = self
            .freelist
            .pop_first_fit(aligned_layout.size(), aligned_layout.align())
        {
            let start_ptr = entry_ptr.cast::<u8>();
            let chunk = unsafe { slice::from_raw_parts_mut(start_ptr, layout.size()) };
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
    pub fn free_chunk(&mut self, chunk: &mut [u8], layout: Layout) {
        let aligned_layout = align_layout(layout);

        // fill with junk
        unsafe {
            chunk.as_mut_ptr().write_bytes(5, chunk.len());
        }

        self.freelist
            .push(chunk.as_mut_ptr(), aligned_layout.size());
    }
}
// SAFETY: LinkedListAllocator represents exclusive ownership over its memory segment
unsafe impl Send for LinkedListAllocator {}

unsafe impl GlobalAlloc for LockedHeapAllocator<LinkedListAllocator> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // println!("global allocating");

        let mut alloc = self.lock();
        let slice = alloc.alloc_chunk(layout).expect("could not allocate");
        slice.as_mut_ptr()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // println!("global deallocating");

        let slice = unsafe { slice::from_raw_parts_mut(ptr, layout.size()) };
        self.lock().free_chunk(slice, layout)
    }
}

fn align_layout(layout: Layout) -> Layout {
    let mut size = layout.size();
    // if requested size is smaller than min size that can be allocated, round up to min_size
    if size < min_size() {
        size = min_size();
    }
    // TODO: take alignment of Hole into account

    unsafe { Layout::from_size_align_unchecked(size, layout.align()) }
}

#[inline]
fn min_size() -> usize {
    size_of::<Hole>()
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

    fn push(&mut self, start_ptr: *mut u8, size: usize) {
        // TODO: insert sorted, not in head

        assert!(size >= min_size(), "hole too small to add to free list");

        let hole_ptr = start_ptr.cast::<Hole>();
        unsafe {
            hole_ptr.write(Hole {
                size,
                next: self.head,
            });
        }
        self.head = hole_ptr;
        self.free_bytes += size;
    }

    /// Returns a pointer to the now-free chunk and removes it from free list
    fn pop_first_fit(&mut self, size: usize, align: usize) -> Option<*mut u8> {
        assert!(size >= min_size(), "size too small to get from free list");

        let split_entry_overhead = min_size();

        let mut prev_entry: *mut Hole = ptr::null_mut();
        let mut current_entry: *mut Hole = self.head;

        // TODO: DRY it up (loop continuation, head update)

        while !current_entry.is_null() {
            let mut front_pad = current_entry.cast::<u8>().align_offset(align);
            if front_pad > 0 {
                let after_overhead_ptr =
                    unsafe { current_entry.cast::<u8>().add(split_entry_overhead) };
                front_pad = split_entry_overhead + after_overhead_ptr.align_offset(align);
            }
            let curr_aligned_size = front_pad + size;

            let hole_size = unsafe { (*current_entry).size };

            if hole_size < curr_aligned_size {
                // move on to the next item
                prev_entry = current_entry;
                current_entry = unsafe { (*current_entry).next };
                continue;
            }

            let back_pad = hole_size - curr_aligned_size;
            if back_pad > 0 && back_pad < split_entry_overhead {
                // move on to the next item
                prev_entry = current_entry;
                current_entry = unsafe { (*current_entry).next };
                continue;
            }

            let pads = (
                if front_pad == 0 {
                    None
                } else {
                    Some(front_pad)
                },
                if back_pad == 0 { None } else { Some(back_pad) },
            );

            match pads {
                (None, None) => {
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
                    return Some(current_entry.cast::<u8>());
                }
                (None, Some(back_pad)) => {
                    // split (make previous entry point to the remainder of the current entry after using up `size`)
                    unsafe {
                        let back_remainder_entry =
                            current_entry.cast::<u8>().add(size).cast::<Hole>();
                        (*back_remainder_entry).size = back_pad;
                        (*back_remainder_entry).next = (*current_entry).next;

                        (*current_entry).size = size;

                        let next = back_remainder_entry;
                        if prev_entry.is_null() {
                            self.head = next;
                        } else {
                            (*prev_entry).next = next;
                        }
                    }
                    self.free_bytes -= size;
                    return Some(current_entry.cast::<u8>());
                }
                (Some(front_pad), None) => {
                    // split (reduce size of current entry)
                    let free_split_entry: *mut Hole;
                    unsafe {
                        free_split_entry = current_entry.cast::<u8>().add(front_pad).cast::<Hole>();
                        (*free_split_entry).size = size;

                        (*current_entry).size = front_pad;
                    }
                    self.free_bytes -= size;
                    return Some(free_split_entry.cast::<u8>());
                }
                (Some(front_pad), Some(back_pad)) => {
                    // split (reduce size of current entry, and make a new entry after `size` is used up)
                    let free_split_entry: *mut Hole;
                    unsafe {
                        free_split_entry = current_entry.cast::<u8>().add(front_pad).cast::<Hole>();
                        (*free_split_entry).size = size;

                        let back_remainder_entry =
                            free_split_entry.cast::<u8>().add(size).cast::<Hole>();
                        (*back_remainder_entry).size = back_pad;
                        (*back_remainder_entry).next = (*current_entry).next;

                        (*current_entry).size = front_pad;
                        (*current_entry).next = back_remainder_entry;
                    }
                    self.free_bytes -= size;
                    return Some(free_split_entry.cast::<u8>());
                }
            }
        }
        None
    }
}

struct Hole {
    // size including this entry/head
    size: usize,
    next: *mut Self,
}
impl Hole {}
