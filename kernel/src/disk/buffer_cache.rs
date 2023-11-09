use alloc::boxed::Box;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicUsize, Ordering};
use crossbeam::queue::ArrayQueue;

use crate::disk::bare_disk;
use crate::sleeplock::{RawSleeplock, Sleeplock, SleeplockGuard};

// TODO: implement
// TODO: needs a sleep lock of some sort

const BLOCK_SIZE: usize = 512;
const BUFFER_CACHE_CAPACITY: usize = 30;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BlockId(u64);

struct Buffer([u8; BLOCK_SIZE]);

struct BlockBuffer {
    block: BlockId,
    data: Sleeplock<Buffer>,
    references: AtomicUsize,
}

impl BlockBuffer {
    async fn lock<'a>(self: &'a Self, cache: &'a BufferCache) -> ExclusiveBlockBufferRef<'a> {
        self.references.fetch_add(1, Ordering::SeqCst);

        let data = self.data.lock().await;
        let unlocked_data = UnlockedBufferData {
            unlocked_data: data,
        };
        ExclusiveBlockBufferRef {
            cache,
            block_buffer: self,
            unlocked_data,
        }
    }
}

struct UnlockedBufferData<'a> {
    unlocked_data: SleeplockGuard<'a, Buffer>,
}

impl<'a> UnlockedBufferData<'a> {
    fn unwrap(&self) -> &Buffer {
        &self.unlocked_data
    }

    fn set(&mut self, new_buffer: Buffer) {
        *self.unlocked_data = new_buffer;
    }
}

struct ExclusiveBlockBufferRef<'a> {
    cache: &'a BufferCache,
    block_buffer: &'a BlockBuffer,
    unlocked_data: UnlockedBufferData<'a>,
}

impl<'a> ExclusiveBlockBufferRef<'a> {
    fn read(&mut self) -> &Buffer {
        // TODO
        self.unlocked_data.unwrap()
    }

    fn write(&mut self, new_buffer: Buffer) {
        self.unlocked_data.set(new_buffer);
        // TODO: actually persist
    }

    fn release(mut self) {
        drop(&mut self)
    }
}

impl<'a> Drop for ExclusiveBlockBufferRef<'a> {
    fn drop(&mut self) {
        // TODO: might work already?
    }
}

struct BufferCache {
    buffers: Sleeplock<[Option<BlockBuffer>; BUFFER_CACHE_CAPACITY]>,
}

impl BufferCache {
    fn new() -> Self {
        BufferCache {
            buffers: Sleeplock::new(core::array::from_fn(|_| None), "buffers cache sleeplock"),
        }
    }

    async fn get<'a>(self: &'a Self, block_id: BlockId) -> ExclusiveBlockBufferRef<'a> {
        let mut buffers = self.buffers.lock().await;

        for entry in &*buffers {
            if let Some(entry) = entry {
                if entry.block == block_id {
                    let entry_ptr = entry as *const _;
                    let entry = unsafe { &*entry_ptr as &BlockBuffer };
                    return entry.lock(self).await;
                }
            }
        }

        // TODO: reverse order to ensure least-recently-used
        for entry in &mut *buffers {
            // TODO: take 0 reference count entries, too
            if entry.is_none() {
                let result = bare_disk::read_block(bare_disk::SectorId(block_id.0)).await;
                match result {
                    Ok(data) => {
                        let block_buffer = BlockBuffer {
                            block: block_id,
                            data: Sleeplock::new(Buffer(*data), "block buffer sleeplock"),
                            references: AtomicUsize::new(0),
                        };
                        *entry = Some(block_buffer);
                        match entry {
                            Some(entry) => {
                                let entry_ptr = entry as *const _;
                                let entry = unsafe { &*entry_ptr as &BlockBuffer };
                                return entry.lock(self).await;
                            }
                            _ => panic!("impossible buffer lock state"),
                        }
                    }
                    Err(_) => panic!("could not read block"),
                }
            }
        }

        panic!("could not find or allocate block");
    }
}

// TODO: implement this

struct LRUCacheEntry<Id, T> {
    id: Id,
    item: Sleeplock<T>,
    ref_count: AtomicUsize, // TODO: make sure no race between acquision of entry & freeing of said entry
}

struct LockedLRUCacheEntry<'a, Id, T> {
    id: Id,
    locked_item: SleeplockGuard<'a, T>,
}

struct LRUCache<const SIZE: usize, Id, T> {
    lock: RawSleeplock,
    // FIXME: should be a linked list or smth
    entries: [Option<LRUCacheEntry<Id, T>>; SIZE],
}

impl<const SIZE: usize, Id, T> LRUCache<SIZE, Id, T> {
    fn new() -> Self {
        LRUCache {
            lock: RawSleeplock::new("lru cache sleeplock"),
            entries: core::array::from_fn(|_| None),
        }
    }

    async fn get<'a>(self: &'a Self, id: Id) -> Option<LockedLRUCacheEntry<'a, Id, T>> {
        let lock_guard = RawSleeplockGuard::acquire(&self.lock);

        for entry in &self.entries {
            if let Some(entry) = entry {
                let entry_ptr = entry as *const LRUCacheEntry<Id, T>;
                let entry = unsafe { &*entry_ptr };

                entry.ref_count.fetch_add(1, Ordering::SeqCst);
                let locked_item = entry.item.lock().await;

                return Some(LockedLRUCacheEntry { id, locked_item });
            }
        }

        // if not found, init in None or least recently used entry (where ref count = 0)

        todo!();
    }
}

struct RawSleeplockGuard<'a> {
    lock: &'a RawSleeplock,
}

impl<'a> RawSleeplockGuard<'a> {
    async fn acquire(lock: &'a RawSleeplock) -> RawSleeplockGuard<'a> {
        lock.acquire().await;
        RawSleeplockGuard { lock }
    }
}

impl<'a> Drop for RawSleeplockGuard<'a> {
    fn drop(&mut self) {
        self.lock.release();
    }
}
