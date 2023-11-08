use core::sync::atomic::AtomicUsize;
use crossbeam::queue::ArrayQueue;

use crate::sleeplock::Sleeplock;

// TODO: implement
// TODO: needs a sleep lock of some sort

const BLOCK_SIZE: usize = 512;
const BUFFER_CACHE_CAPACITY: usize = 30;

struct BlockId {
    number: usize,
}

struct Buffer([u8; BLOCK_SIZE]);

struct BlockBuffer {
    block: BlockId,
    data: Sleeplock<Buffer>,
    references: AtomicUsize,
}

impl BlockBuffer {}

struct ExclusiveBlockBufferRef<'a> {
    block_buffer: &'a BlockBuffer,
}

impl<'a> ExclusiveBlockBufferRef<'a> {
    fn read(&mut self) {}

    fn write(&mut self) {}

    fn release(mut self) {
        drop(&mut self)
    }
}

impl<'a> Drop for ExclusiveBlockBufferRef<'a> {
    fn drop(&mut self) {
        // TODO
    }
}

struct BufferCache {
    buffers: Sleeplock<ArrayQueue<BlockBuffer>>,
}

impl BufferCache {
    fn new() -> Self {
        BufferCache {
            buffers: Sleeplock::new(
                ArrayQueue::new(BUFFER_CACHE_CAPACITY),
                "buffers queue sleeplock",
            ),
        }
    }

    async fn get(&self) -> ExclusiveBlockBufferRef {
        todo!("xxx")
    }
}
