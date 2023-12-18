use crate::device::virtio_blk::VirtIOBlk;
use crate::share::Global;
use crate::spinlock::Spinlock;

mod bare_disk;
pub mod buffer_cache;
pub mod fs;

pub use bare_disk::*;
