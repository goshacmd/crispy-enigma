pub const SECTOR_SIZE: usize = 512;
pub const BLOCK_SIZE: usize = 1024;

pub const MAGIC: u32 = 0x503a;
pub const DIRECT_POINTERS: usize = 10;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Superblock {
    pub magic: u32,
    pub block_size: u32,
    pub data_block_count: BlockNumber,
    pub inode_count: InodeNumber,
    pub free_data_blocks: BlockNumber,
    pub free_inodes: InodeNumber,
}

#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlockNumber(pub u32);

impl BlockNumber {
    pub fn hole() -> Self {
        BlockNumber(0)
    }

    pub fn is_hole(&self) -> bool {
        self.0 == 0
    }
}

impl core::ops::Add for BlockNumber {
    type Output = BlockNumber;

    fn add(self, rhs: Self) -> Self::Output {
        BlockNumber(self.0 + rhs.0)
    }
}

impl core::ops::Add<u32> for BlockNumber {
    type Output = BlockNumber;

    fn add(self, rhs: u32) -> Self::Output {
        BlockNumber(self.0 + rhs)
    }
}

#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct InodeNumber(pub u32);

impl InodeNumber {
    pub fn hole() -> Self {
        InodeNumber(0)
    }

    pub fn is_hole(&self) -> bool {
        self.0 == 0
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Inode {
    pub kind: InodeKind,
    pub block_count: BlockNumber,
    pub size: u64, // bytes
    pub direct_blocks: [BlockNumber; DIRECT_POINTERS],
    // TODO: 2 and 3 level indirect blocks?
}
impl Inode {
    pub fn empty_file() -> Self {
        Inode {
            kind: InodeKind::File,
            block_count: BlockNumber(0),
            size: 0,
            direct_blocks: [BlockNumber::hole(); DIRECT_POINTERS],
        }
    }

    pub fn empty_dir() -> Self {
        Inode {
            kind: InodeKind::Directory,
            block_count: BlockNumber(0),
            size: 0,
            direct_blocks: [BlockNumber::hole(); DIRECT_POINTERS],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.block_count.0 == 0
    }
}
pub const INODE_TABLE_ENTRY_SIZE: usize = core::mem::size_of::<Inode>();

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InodeKind {
    Directory = 0,
    File = 1,
}

#[derive(Debug)]
pub struct FsLayout {
    pub total_blocks: usize,
    pub inode_bitmap_blocks: usize,
    pub data_bitmap_blocks: usize,
    pub inode_table_blocks: usize,
    pub max_inodes: usize,
    pub max_data_blocks: usize,
}

pub const INODE_TABLE_ENTRIES_PER_BLOCK: usize = BLOCK_SIZE / INODE_TABLE_ENTRY_SIZE;
pub fn compute_fs_layout(size: usize) -> Result<FsLayout, ()> {
    let blocks = size / BLOCK_SIZE;
    let usable_blocks = blocks - 1; // minus superblock

    // FIXME: dynamic instead of hard coded
    if usable_blocks <= 128 {
        return Err(());
    }

    let inode_table_blocks: usize = blocks / 10; // TODO
    let max_inodes = inode_table_blocks * INODE_TABLE_ENTRIES_PER_BLOCK;
    let inode_bitmap_blocks = divide_and_round_up(max_inodes, BLOCK_SIZE);

    let usable_blocks = usable_blocks - inode_bitmap_blocks - inode_table_blocks;

    let data_bitmap_blocks = divide_and_round_up(usable_blocks, BLOCK_SIZE + 1);
    let max_data_blocks = usable_blocks - data_bitmap_blocks;

    Ok(FsLayout {
        total_blocks: blocks,
        inode_bitmap_blocks,
        data_bitmap_blocks,
        inode_table_blocks,
        max_inodes,
        max_data_blocks,
    })
}

pub fn divide_and_round_up(what: usize, by_what: usize) -> usize {
    (what / by_what) + (if what % by_what > 0 { 1 } else { 0 })
}
