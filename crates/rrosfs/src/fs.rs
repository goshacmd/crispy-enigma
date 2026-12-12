use bit_field::BitField;

use alloc::vec::Vec;
use core::mem::{size_of, size_of_val};

use crate::block_device::{BlockBuf, BlockDevice};
use crate::fs_api::{self, FsApi};
use crate::layout::{
    BLOCK_SIZE, BlockNumber, DIRECT_POINTERS, INODE_TABLE_ENTRIES_PER_BLOCK, Inode, InodeKind,
    InodeNumber, MAGIC, Superblock, compute_fs_layout, divide_and_round_up,
};
use crate::sliced_block_device::{ExclusivelyOwnedBlockDevSlice, slice_block_dev_into_5};
use crate::{Path, ShortAsciiString};

fn read_struct<T: Copy>(buf: &BlockBuf) -> T {
    read_struct_at_offset::<T>(buf, 0)
}

fn read_struct_at_offset<T: Copy>(buf: &BlockBuf, offset: isize) -> T {
    if size_of::<T>() > BLOCK_SIZE {
        panic!("cannot read a struct larger than block size");
    }
    if (size_of::<T>() * (offset as usize + 1)) > BLOCK_SIZE {
        panic!("cannot read a struct at an out-of-bounds offset");
    }

    let first_ptr = &buf.0[0] as *const _ as *const T;
    unsafe {
        let entry_ptr = first_ptr.offset(offset);
        entry_ptr.read_unaligned()
    }
}

fn write_struct<T: Copy>(buf: &mut BlockBuf, val: T) {
    write_struct_at_offset(buf, 0, val);
}

fn write_struct_at_offset<T: Copy>(buf: &mut BlockBuf, offset: isize, val: T) {
    if size_of::<T>() > BLOCK_SIZE {
        panic!("cannot read a struct larger than block size");
    }
    if (size_of::<T>() * (offset as usize + 1)) > BLOCK_SIZE {
        panic!("cannot read a struct at an out-of-bounds offset");
    }

    let first_ptr = &mut buf.0[0] as *mut _ as *mut T;
    unsafe {
        let entry_ptr = first_ptr.offset(offset);
        entry_ptr.write_unaligned(val);
    }
}

pub async fn mkfs(dev: &mut impl BlockDevice) {
    let layout = compute_fs_layout(dev.size()).expect("too small");

    let mut superblock = Superblock {
        magic: MAGIC,
        block_size: BLOCK_SIZE as u32,
        data_block_count: BlockNumber(layout.max_data_blocks as u32),
        inode_count: InodeNumber(layout.max_inodes as u32),
        free_data_blocks: BlockNumber(layout.max_data_blocks as u32),
        free_inodes: InodeNumber(layout.max_inodes as u32),
    };

    let mut root = Inode {
        kind: InodeKind::Directory,
        block_count: BlockNumber(1),
        size: 0,
        direct_blocks: [BlockNumber::hole(); DIRECT_POINTERS],
    };
    root.direct_blocks[0] = BlockNumber(1);

    superblock.free_data_blocks = BlockNumber(superblock.free_data_blocks.0 - root.block_count.0);
    superblock.free_inodes = InodeNumber(superblock.free_inodes.0 - 1);

    for block_num in 0..layout.total_blocks {
        let mut empty = BlockBuf::empty();

        if block_num == 0 {
            // superblock
            write_struct(&mut empty, superblock);
            dev.write_block(BlockNumber(block_num as u32), &empty)
                .await
                .unwrap();
        } else if block_num == 1 {
            // data bitmap
            empty.0[0].set_bit(1, true);
            dev.write_block(BlockNumber(block_num as u32), &empty)
                .await
                .unwrap();
        } else if block_num == 1 + layout.data_bitmap_blocks {
            // inode bitmap
            empty.0[0].set_bit(1, true);
            dev.write_block(BlockNumber(block_num as u32), &empty)
                .await
                .unwrap();
        } else if block_num == 1 + layout.data_bitmap_blocks + layout.inode_bitmap_blocks {
            // inode table
            write_struct_at_offset(&mut empty, 1, root);
            dev.write_block(BlockNumber(block_num as u32), &empty)
                .await
                .unwrap();
        } else if block_num
            == 1 + layout.data_bitmap_blocks
                + layout.inode_bitmap_blocks
                + layout.inode_table_blocks
                + 1
        {
            // first data block
            let root_dir_contents = DirectoryContents::empty();
            let bytes = serialize_directory_contents(&root_dir_contents);
            for idx in 0..bytes.len() {
                empty.0[idx] = bytes[idx];
            }
            dev.write_block(BlockNumber(block_num as u32), &empty)
                .await
                .unwrap();
        } else {
            dev.write_block(BlockNumber(block_num as u32), &empty)
                .await
                .unwrap();
        }
    }
}

pub struct Fs<'a, Dev: BlockDevice> {
    superblock: ManagedSuperblock<'a, Dev>,
    data_bitmap: ManagedBitmap<'a, Dev>,
    inode_bitmap: ManagedBitmap<'a, Dev>,
    inode_table: InodeTable<'a, Dev>,
    data_blocks: DataBlocks<'a, Dev>,
}

impl<'a, Dev: BlockDevice> Fs<'a, Dev> {
    pub async fn init(dev: &'a mut Dev) -> Result<Self, ()> {
        let mut superblk_buf = BlockBuf::empty();
        dev.read_block(BlockNumber(0), &mut superblk_buf)
            .await
            .map_err(|_| ())?;
        let superblock = read_struct::<Superblock>(&superblk_buf);
        if superblock.magic == MAGIC {
            let inode_bitmap_blocks =
                divide_and_round_up(superblock.inode_count.0 as usize, BLOCK_SIZE) as u32;
            let data_bitmap_blocks =
                divide_and_round_up(superblock.data_block_count.0 as usize, BLOCK_SIZE) as u32;
            let inode_table_blocks = divide_and_round_up(
                superblock.inode_count.0 as usize,
                INODE_TABLE_ENTRIES_PER_BLOCK,
            ) as u32;

            let (
                superblock_dev,
                data_bitmap_dev,
                inode_bitmap_dev,
                inode_table_dev,
                data_blocks_dev,
            ) = slice_block_dev_into_5(
                dev,
                (
                    BlockNumber(1),
                    BlockNumber(data_bitmap_blocks),
                    BlockNumber(inode_bitmap_blocks),
                    BlockNumber(inode_table_blocks),
                    superblock.data_block_count,
                ),
            )
            .expect("could not slice block device");

            let managed_superblock = ManagedSuperblock {
                slice_dev: superblock_dev,
                latest: superblock,
            };
            let data_bitmap = ManagedBitmap {
                slice_dev: data_bitmap_dev,
            };
            let inode_bitmap = ManagedBitmap {
                slice_dev: inode_bitmap_dev,
            };
            let inode_table = InodeTable {
                slice_dev: inode_table_dev,
            };
            let data_blocks = DataBlocks {
                slice_dev: data_blocks_dev,
            };

            Ok(Self {
                superblock: managed_superblock,
                data_bitmap,
                inode_bitmap,
                inode_table,
                data_blocks,
            })
        } else {
            Err(())
        }
    }

    // TODO: refactor similarities out of mk_dir and mk_file

    async fn mk_dir(&mut self, path: &Path) -> Result<InodeNumber, &'static str> {
        if path.segments().len() == 0 {
            return Err("root directory already exists");
        }

        let (holder_dir_path, new_dir) =
            path.dirname_and_filename().ok_or("could not parse path")?;

        let holder_dir_inode_num = self
            .resolve_path_to_inode(&holder_dir_path)
            .await
            .ok_or("could not find parent directory")?;
        let holder_dir = Directory::new(holder_dir_inode_num);
        let mut contents = holder_dir.read(self).await?;

        let new_dir_inode_num = self
            ._allocate_inode()
            .await
            .ok_or("not enough free space left")?;
        let new_dir_inode = Inode::empty_dir();
        self.inode_table
            .set(new_dir_inode_num, new_dir_inode)
            .await
            .map_err(|_| "could not create inode")?;

        contents
            .add(DirectoryEntry {
                name: new_dir,
                inode_num: new_dir_inode_num,
            })
            .expect("could not add file to directory");
        holder_dir.write(self, &contents).await?;

        Ok(new_dir_inode_num)
    }

    async fn mk_file(&mut self, path: &Path) -> Result<InodeNumber, &'static str> {
        let (holder_dir_path, new_file) =
            path.dirname_and_filename().ok_or("could not parse path")?;

        let holder_dir_inode_num = self
            .resolve_path_to_inode(&holder_dir_path)
            .await
            .ok_or("could not find parent directory")?;
        let holder_dir = Directory::new(holder_dir_inode_num);
        let mut contents = holder_dir.read(self).await?;

        let new_file_inode_num = self
            ._allocate_inode()
            .await
            .ok_or("not enough free space left")?;
        let new_file_inode = Inode::empty_file();
        self.inode_table
            .set(new_file_inode_num, new_file_inode)
            .await
            .map_err(|_| "could not create inode")?;

        contents
            .add(DirectoryEntry {
                name: new_file,
                inode_num: new_file_inode_num,
            })
            .expect("could not add file to directory");
        holder_dir.write(self, &contents).await?;

        Ok(new_file_inode_num)
    }

    async fn resolve_path_to_inode(&mut self, path: &Path) -> Option<InodeNumber> {
        if path.is_root() {
            // root dir
            return Some(InodeNumber(1));
        }

        let mut remaining_segments = path.segments().clone();
        let filename = remaining_segments.pop().unwrap();
        remaining_segments.reverse();

        let mut holder_dir = Directory::new(InodeNumber(1));
        let mut contents = holder_dir.read(self).await.ok()?;

        while let Some(seg_name) = remaining_segments.pop() {
            let inode_num = contents.find(seg_name)?;
            holder_dir = Directory::new(inode_num);
            contents = holder_dir.read(self).await.ok()?;
        }

        contents.find(filename)
    }

    async fn _allocate_inode(&mut self) -> Option<InodeNumber> {
        if self.superblock.get_latest().free_inodes.0 < 1 {
            return None;
        }

        let num = self
            .inode_bitmap
            .allocate()
            .await
            .expect("impossible state");

        self.superblock.decrement_free_inodes(1).await.ok()?;

        Some(InodeNumber(num))
    }

    async fn _allocate_data_block(&mut self) -> Option<BlockNumber> {
        if self.superblock.get_latest().free_data_blocks.0 < 1 {
            return None;
        }

        let num = self.data_bitmap.allocate().await.expect("impossible state");

        self.superblock.decrement_data_blocks(1).await.ok()?;

        Some(BlockNumber(num))
    }

    async fn _free_data_block(&mut self, block_num: BlockNumber) -> Result<(), &'static str> {
        self.data_bitmap.free(block_num.0).await?;
        self.superblock.increment_data_blocks(1).await?;
        self.data_blocks
            .write(block_num, &BlockBuf::empty())
            .await?;
        Ok(())
    }
}

impl<'a, Dev: BlockDevice> FsApi for Fs<'a, Dev> {
    async fn mkdir(&mut self, path: &Path) -> Result<InodeNumber, &'static str> {
        self.mk_dir(path).await
    }

    async fn touch(&mut self, path: &Path) -> Result<InodeNumber, &'static str> {
        self.mk_file(path).await
    }

    async fn read_file_all(&mut self, path: &Path) -> Result<Vec<u8>, &'static str> {
        let inode_num = self
            .resolve_path_to_inode(path)
            .await
            .ok_or("file does not exist")?;
        // TODO: prevent from working on directories
        read_all(self, inode_num).await
    }

    async fn write_file_all(&mut self, path: &Path, content: &[u8]) -> Result<(), &'static str> {
        let inode_num = self
            .resolve_path_to_inode(path)
            .await
            .ok_or("file does not exist")?;
        // TODO: prevent from working on directories
        write_all(self, inode_num, content).await
    }

    async fn read_dir(&mut self, path: &Path) -> Result<Vec<fs_api::DirectoryEntry>, &'static str> {
        let inode_num = self
            .resolve_path_to_inode(path)
            .await
            .ok_or("could not resolve path")?;
        let root_dir = Directory::new(inode_num);
        let contents = root_dir.read(self).await?;
        let mut out = Vec::<fs_api::DirectoryEntry>::with_capacity(contents.len());

        for entry in contents.0 {
            out.push(fs_api::DirectoryEntry {
                filename: entry.name,
                inode_num: entry.inode_num,
            });
        }

        Ok(out)
    }

    async fn stat(&mut self, path: &Path) -> Result<fs_api::Stat, &'static str> {
        let inode_num = self
            .resolve_path_to_inode(path)
            .await
            .ok_or("file does not exist")?;
        let inode = self
            .inode_table
            .get(inode_num)
            .await
            .ok_or("inode does not exist")?;

        Ok(fs_api::Stat {
            inode_num,
            size_bytes: inode.size,
            filetype: match inode.kind {
                InodeKind::File => fs_api::FileType::RegularFile,
                InodeKind::Directory => fs_api::FileType::Directory,
            },
        })
    }
}

async fn read_all<'a, 'b: 'a, Dev: BlockDevice>(
    fs: &'a mut Fs<'b, Dev>,
    inode_num: InodeNumber,
) -> Result<Vec<u8>, &'static str> {
    let inode = fs
        .inode_table
        .get(inode_num)
        .await
        .ok_or("could not find the inode")?;
    let mut out_buf = Vec::<u8>::with_capacity(inode.size as usize);
    // TODO: read more than one block if needed

    if inode.size == 0 {
        return Ok(out_buf);
    }

    let mut block_buf = BlockBuf::empty(); // FIXME: read into out_buf directly? (might be unsafe + needs block device support)
    fs.data_blocks
        .read(inode.direct_blocks[0], &mut block_buf)
        .await?;
    for byte_idx in 0..inode.size {
        out_buf.push(block_buf.0[byte_idx as usize]);
    }

    Ok(out_buf)
}

async fn write_all<'a, 'b: 'a, Dev: BlockDevice>(
    fs: &'a mut Fs<'b, Dev>,
    inode_num: InodeNumber,
    data: &[u8],
) -> Result<(), &'static str> {
    let mut inode = fs
        .inode_table
        .get(inode_num)
        .await
        .ok_or("could not find the inode")?;

    let blocks = divide_and_round_up(data.len(), BLOCK_SIZE);

    if blocks > 1 {
        // TODO:
        return Err("multi-block files not yet supported");
    }

    if data.len() == 0 {
        inode.size = 0;
        inode.block_count = BlockNumber(0);
        // TODO: clear other slots, too
        inode.direct_blocks[0] = BlockNumber(0);
        fs.inode_table
            .set(inode_num, inode)
            .await
            .map_err(|_| "could not update inode")?;
        return Ok(());
    }

    if inode.size == 0 {
        if fs.superblock.get_latest().free_data_blocks.0 < blocks as u32 {
            return Err("not enough free space left");
        }

        inode.block_count = BlockNumber(1);
        let block_num = fs
            ._allocate_data_block()
            .await
            .ok_or("could not allocate a block")?;
        inode.direct_blocks[0] = block_num;
        fs.inode_table
            .set(inode_num, inode)
            .await
            .map_err(|_| "could not update inode")?;
    }

    inode.size = data.len() as u64;
    fs.inode_table
        .set(inode_num, inode)
        .await
        .map_err(|_| "could not update inode")?;

    let mut block_buf = BlockBuf::empty();
    for idx in 0..data.len() {
        block_buf.0[idx] = data[idx];
    }

    fs.data_blocks
        .write(inode.direct_blocks[0], &block_buf)
        .await?;

    Ok(())
}

struct Directory {
    inode_num: InodeNumber,
}
impl Directory {
    fn new(inode_num: InodeNumber) -> Self {
        // TODO: validate that it's a directory here?
        Directory { inode_num }
    }

    async fn read<'a, 'b: 'a, Dev: BlockDevice>(
        &self,
        fs: &'a mut Fs<'b, Dev>,
    ) -> Result<DirectoryContents, &'static str> {
        // TODO: validate in the constructor instead?
        let inode = fs
            .inode_table
            .get(self.inode_num)
            .await
            .ok_or("could not find inode")?;
        if inode.kind != InodeKind::Directory {
            return Err("not a directory");
        }
        let bytes = read_all(fs, self.inode_num).await?;
        deserialize_directory_contents(bytes.as_slice()).ok_or("could not parse directory")
    }

    async fn write<'a, 'b: 'a, Dev: BlockDevice>(
        &self,
        fs: &'a mut Fs<'b, Dev>,
        contents: &DirectoryContents,
    ) -> Result<(), &'static str> {
        let bytes = serialize_directory_contents(contents);
        write_all(fs, self.inode_num, bytes.as_slice()).await
    }
}

// TODO: variable-length file names
#[derive(Debug)]
struct DirectoryContents(Vec<DirectoryEntry>);
impl DirectoryContents {
    fn empty() -> Self {
        DirectoryContents(Vec::new())
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn add(&mut self, new_entry: DirectoryEntry) -> Result<(), &'static str> {
        for entry in &self.0 {
            if entry.name == new_entry.name {
                return Err("file with the same name already exists in directory");
            }
        }

        // TODO: err if not enough space?

        self.0.push(new_entry);
        Ok(())
    }

    fn find(&self, filename: ShortAsciiString) -> Option<InodeNumber> {
        for entry in &self.0 {
            if entry.name == filename {
                return Some(entry.inode_num);
            }
        }
        None
    }
}

fn serialize_directory_contents(contents: &DirectoryContents) -> Vec<u8> {
    // TODO: refactor this?

    let mut buf = Vec::with_capacity(contents.len() * DIRECTORY_ENTRY_SIZE);

    if contents.len() == 0 {
        return buf;
    }

    for entry in &contents.0 {
        let entry_byte_ptr = entry as *const _ as *const u8;
        let byte_slice = unsafe { core::slice::from_raw_parts(entry_byte_ptr, size_of_val(entry)) };
        for byte in byte_slice {
            buf.push(*byte);
        }
    }

    buf
}

fn deserialize_directory_contents(buf: &[u8]) -> Option<DirectoryContents> {
    if buf.len() % DIRECTORY_ENTRY_SIZE != 0 {
        return None;
    }
    let entries = buf.len() / DIRECTORY_ENTRY_SIZE;
    let mut vec = Vec::<DirectoryEntry>::with_capacity(entries);

    // FIXME: refactor this? avoid copying etc
    for entry_idx in 0..entries {
        let start_byte = entry_idx * DIRECTORY_ENTRY_SIZE;
        let entry_ptr = &buf[start_byte] as *const u8 as *const DirectoryEntry;
        let entry = unsafe { entry_ptr.read() };
        vec.push(entry);
    }

    Some(DirectoryContents(vec))
}

struct ManagedSuperblock<'a, Dev: BlockDevice> {
    slice_dev: ExclusivelyOwnedBlockDevSlice<'a, Dev>,
    latest: Superblock,
}

impl<'a, Dev: BlockDevice> ManagedSuperblock<'a, Dev> {
    fn get_latest(&self) -> &Superblock {
        &self.latest
    }

    async fn update<F: FnOnce(&mut Superblock)>(&mut self, f: F) -> Result<(), &'static str> {
        f(&mut self.latest);

        let mut superblock_buf = BlockBuf::empty();
        write_struct(&mut superblock_buf, self.latest);

        self.slice_dev
            .write_block(BlockNumber(0), &superblock_buf)
            .await
    }

    async fn decrement_free_inodes(&mut self, by: u32) -> Result<(), &'static str> {
        self.update(|superblock| {
            superblock.free_inodes.0 -= by;
        })
        .await
    }

    async fn increment_free_inodes(&mut self, by: u32) -> Result<(), &'static str> {
        self.update(|superblock| {
            superblock.free_inodes.0 += by;
        })
        .await
    }

    async fn decrement_data_blocks(&mut self, by: u32) -> Result<(), &'static str> {
        self.update(|superblock| {
            superblock.free_data_blocks.0 -= by;
        })
        .await
    }

    async fn increment_data_blocks(&mut self, by: u32) -> Result<(), &'static str> {
        self.update(|superblock| {
            superblock.free_data_blocks.0 += by;
        })
        .await
    }
}

// TODO: extract general purpose Bitmap struct
struct ManagedBitmap<'a, Dev: BlockDevice> {
    slice_dev: ExclusivelyOwnedBlockDevSlice<'a, Dev>,
}
impl<'a, Dev: BlockDevice> ManagedBitmap<'a, Dev> {
    async fn allocate(&mut self) -> Option<u32> {
        '_pages: for page in 0..self.slice_dev.len().0 {
            let block = BlockNumber(page);
            let mut buf = BlockBuf::empty();
            self.slice_dev.read_block(block, &mut buf).await.ok()?;
            '_lines: for line in 0..BLOCK_SIZE {
                'bits: for bit in 0..8 {
                    // never allocate inode/data block #0
                    if page == 0 && line == 0 && bit == 0 {
                        continue 'bits;
                    }
                    if buf.0[line].get_bit(bit) == false {
                        let idx = (page * BLOCK_SIZE as u32 * 8) + (line as u32 * 8) + bit as u32;

                        buf.0[line].set_bit(bit, true);
                        self.slice_dev.write_block(block, &buf).await.ok()?;
                        return Some(idx);
                    }
                }
            }
        }

        return None;
    }

    async fn free(&mut self, idx: u32) -> Result<(), &'static str> {
        let page = idx / BLOCK_SIZE as u32;
        let offset = idx % BLOCK_SIZE as u32;
        let line = offset / 8;
        let bit = offset % 8;

        let block = BlockNumber(page);
        let mut buf = BlockBuf::empty();
        self.slice_dev.read_block(block, &mut buf).await?;
        buf.0[line as usize].set_bit(bit as usize, false);
        self.slice_dev.write_block(block, &buf).await?;

        Ok(())
    }
}

struct InodeTable<'a, Dev: BlockDevice> {
    slice_dev: ExclusivelyOwnedBlockDevSlice<'a, Dev>,
}
impl<'a, Dev: BlockDevice> InodeTable<'a, Dev> {
    async fn get(&mut self, inode_number: InodeNumber) -> Option<Inode> {
        let (page, offset) = self.get_page_and_offset(inode_number)?;

        let mut buf = BlockBuf::empty();
        self.slice_dev
            .read_block(BlockNumber(page), &mut buf)
            .await
            .ok()?;

        Some(read_struct_at_offset::<Inode>(&buf, offset as isize))
    }

    async fn set(&mut self, inode_number: InodeNumber, inode: Inode) -> Result<(), ()> {
        let (page, offset) = self.get_page_and_offset(inode_number).ok_or(())?;

        let mut buf = BlockBuf::empty();
        self.slice_dev
            .read_block(BlockNumber(page), &mut buf)
            .await
            .map_err(|_| ())?;

        write_struct_at_offset(&mut buf, offset as isize, inode);

        self.slice_dev
            .write_block(BlockNumber(page), &buf)
            .await
            .map_err(|_| ())?;

        Ok(())
    }

    async fn update<F: FnOnce(&mut Inode)>(
        &mut self,
        inode_number: InodeNumber,
        f: F,
    ) -> Result<(), ()> {
        let mut inode = self.get(inode_number).await.ok_or(())?;
        f(&mut inode);
        self.set(inode_number, inode).await
    }

    async fn update_size(&mut self, inode_number: InodeNumber, new_size: u64) -> Result<(), ()> {
        self.update(inode_number, |inode| {
            inode.size = new_size;
        })
        .await
    }

    fn get_page_and_offset(&self, inode_number: InodeNumber) -> Option<(u32, u32)> {
        let page = inode_number.0 / INODE_TABLE_ENTRIES_PER_BLOCK as u32;
        let offset = inode_number.0 % INODE_TABLE_ENTRIES_PER_BLOCK as u32;
        if page >= self.slice_dev.len().0 {
            return None;
        }
        Some((page, offset))
    }
}

struct DataBlocks<'a, Dev: BlockDevice> {
    slice_dev: ExclusivelyOwnedBlockDevSlice<'a, Dev>,
}
impl<'a, Dev: BlockDevice> DataBlocks<'a, Dev> {
    // TODO: read at most `size` into buf?

    async fn read(
        &mut self,
        block_number: BlockNumber,
        buf: &mut BlockBuf,
    ) -> Result<(), &'static str> {
        self.slice_dev.read_block(block_number, buf).await
    }

    async fn write(
        &mut self,
        block_number: BlockNumber,
        buf: &BlockBuf,
    ) -> Result<(), &'static str> {
        self.slice_dev.write_block(block_number, buf).await
    }
}

const DIRECTORY_ENTRIES_PER_BLOCK: usize = BLOCK_SIZE / DIRECTORY_ENTRY_SIZE;

const DIRECTORY_ENTRY_SIZE: usize = core::mem::size_of::<DirectoryEntry>();

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct DirectoryEntry {
    name: ShortAsciiString,
    inode_num: InodeNumber,
}
impl DirectoryEntry {
    fn hole() -> Self {
        DirectoryEntry {
            name: ShortAsciiString::empty(),
            inode_num: InodeNumber::hole(),
        }
    }
    fn is_hole(&self) -> bool {
        self.inode_num.is_hole()
    }
}
