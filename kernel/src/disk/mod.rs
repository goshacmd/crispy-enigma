use crate::device::virtio_blk::VirtIOBlk;
use crate::share::Global;
use crate::spinlock::Spinlock;

mod bare_disk;
pub use bare_disk::*;
