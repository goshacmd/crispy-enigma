use crate::spinlock::Spinlock;
use crossbeam::queue::ArrayQueue;

// TODO: implement
// TODO: needs a sleep lock of some sort

const BLOCK_SIZE: usize = 512;

struct BlockId {
    number: usize,
}

struct Buffer([u8; BLOCK_SIZE]);

struct BlockBuffer {
    block: BlockId,
    data: Spinlock<Buffer>,
}

struct BufferCache {
    buffers: Spinlock<ArrayQueue<BlockBuffer>>,
}
