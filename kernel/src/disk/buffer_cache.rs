use crossbeam::queue::ArrayQueue;

use crate::sleeplock::Sleeplock;

// TODO: implement
// TODO: needs a sleep lock of some sort

const BLOCK_SIZE: usize = 512;

struct BlockId {
    number: usize,
}

struct Buffer([u8; BLOCK_SIZE]);

struct BlockBuffer {
    block: BlockId,
    data: Sleeplock<Buffer>,
}

struct BufferCache {
    buffers: Sleeplock<ArrayQueue<BlockBuffer>>,
}
