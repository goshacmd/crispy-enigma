use rrosfs::block_device::{BlockDevice, SectorBuf};
use rrosfs::{Fs, FsApi};

// TODO

pub struct OsDisk {
    size: u64,
}
impl OsDisk {
    pub fn get() -> Self {
        // FIXME: avoid hardcoding this! read from disc driver instead
        // and make OsDisk a singleton
        OsDisk {
            size: 10 * 1024 * 1024,
        }
    }
}

impl BlockDevice for OsDisk {
    fn size(&self) -> usize {
        self.size as usize
    }

    async fn read(&mut self, sector: usize, dest: &mut SectorBuf) -> Result<(), &'static str> {
        let result = super::read_block(super::SectorId(sector as u64)).await;

        match result {
            Ok(sector_box) => {
                unsafe {
                    core::ptr::copy_nonoverlapping(sector_box.as_ptr(), dest.0.as_mut_ptr(), 512)
                };
                drop(sector_box);
                Ok(())
            }
            Err(_) => {
                // TODO: better formatting of errors
                Err("disk read failed")
            }
        }
    }

    async fn write(&mut self, sector: usize, buf: &SectorBuf) -> Result<(), &'static str> {
        // TODO:
        unimplemented!("fs writes not yet supported")
    }
}

pub async fn get_fs<'a>(disk: &'a mut OsDisk) -> Result<impl FsApi + 'a, &'static str> {
    let fs = Fs::init(disk).await.map_err(|_| "fs init failed")?;
    Ok(fs)
}

// TODO: VFS struct to wrap filesystem(s), provide multi-mount points, etc - and expose that interface instead to outside this module
// TODO: fs api's should be lower-level
