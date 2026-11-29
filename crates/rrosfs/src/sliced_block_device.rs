use core::marker::PhantomData;

use crate::block_device::{BlockBuf, BlockDevice};
use crate::layout::BlockNumber;

// FIXME: invalidate `dev` (by taking ownership instead of accepting a reference, maybe?)
pub fn slice_block_dev_into_5<'a, Dev: BlockDevice>(
    dev: &'a mut Dev,
    partitioning: (
        BlockNumber,
        BlockNumber,
        BlockNumber,
        BlockNumber,
        BlockNumber,
    ),
) -> Result<
    (
        ExclusivelyOwnedBlockDevSlice<'a, Dev>,
        ExclusivelyOwnedBlockDevSlice<'a, Dev>,
        ExclusivelyOwnedBlockDevSlice<'a, Dev>,
        ExclusivelyOwnedBlockDevSlice<'a, Dev>,
        ExclusivelyOwnedBlockDevSlice<'a, Dev>,
    ),
    &'static str,
> {
    let dev_ptr = dev as *mut Dev;

    let (len_1, len_2, len_3, len_4, len_5) = partitioning;
    let start_1 = BlockNumber(0);
    let start_2 = start_1 + len_1;
    let start_3 = start_2 + len_2;
    let start_4 = start_3 + len_3;
    let start_5 = start_4 + len_4;

    let total_len = start_5 + len_5;
    if total_len > dev.size_blocks() {
        return Err("sliced more than the entire block device");
    } else if total_len < dev.size_blocks() {
        return Err("did not slice the entire block device");
    }

    let slice_1 = ExclusivelyOwnedBlockDevSlice {
        dev_ptr,
        dev: &PhantomData,
        starting_block: start_1,
        len: len_1,
    };
    let slice_2 = ExclusivelyOwnedBlockDevSlice {
        dev_ptr,
        dev: &PhantomData,
        starting_block: start_2,
        len: len_2,
    };
    let slice_3 = ExclusivelyOwnedBlockDevSlice {
        dev_ptr,
        dev: &PhantomData,
        starting_block: start_3,
        len: len_3,
    };
    let slice_4 = ExclusivelyOwnedBlockDevSlice {
        dev_ptr,
        dev: &PhantomData,
        starting_block: start_4,
        len: len_4,
    };
    let slice_5 = ExclusivelyOwnedBlockDevSlice {
        dev_ptr,
        dev: &PhantomData,
        starting_block: start_5,
        len: len_5,
    };

    Ok((slice_1, slice_2, slice_3, slice_4, slice_5))
}

// FIXME: this doesn't truly "own" but uses a pointer instead. maybe rethink that?
pub struct ExclusivelyOwnedBlockDevSlice<'a, Dev: BlockDevice> {
    dev_ptr: *mut Dev,
    dev: &'a PhantomData<Dev>,
    starting_block: BlockNumber,
    len: BlockNumber,
}

impl<'a, Dev: BlockDevice> ExclusivelyOwnedBlockDevSlice<'a, Dev> {
    pub fn len(&self) -> BlockNumber {
        self.len
    }

    pub async fn read_block(
        &mut self,
        block_num: BlockNumber,
        dest: &mut BlockBuf,
    ) -> Result<(), &'static str> {
        if block_num >= self.len {
            panic!("attempting to read an out-of-bounds block");
        }
        unsafe {
            (*self.dev_ptr)
                .read_block(self.starting_block + block_num, dest)
                .await
        }
    }

    pub async fn write_block(
        &mut self,
        block_num: BlockNumber,
        src: &BlockBuf,
    ) -> Result<(), &'static str> {
        if block_num >= self.len {
            panic!("attempting to write an out-of-bounds block");
        }
        unsafe {
            (*self.dev_ptr)
                .write_block(self.starting_block + block_num, src)
                .await
        }
    }
}
