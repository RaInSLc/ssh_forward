//! A staging path is shared with OpenSSH, which can append keys. Keep a
//! reference to the created object for the entire lifetime of the stage.
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

pub(super) struct Owner {
    pin: File,
    #[cfg(unix)]
    directory: File,
}

#[cfg(unix)]
fn changed() -> io::Error {
    io::Error::other("临时信任记录的文件身份已变化或无法确认")
}

#[cfg(windows)]
mod windows {
    use super::*;
    use ssh_forward_config::verify_stage;
    use std::{
        fs::OpenOptions,
        mem::size_of,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::{
        Foundation::GENERIC_READ,
        Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FileDispositionInfo, SetFileInformationByHandle,
        },
    };

    impl Owner {
        pub(in super::super) fn capture(file: &File, path: &Path) -> io::Result<Self> {
            // Attribute-only access pins the file ID without holding a writer
            // open across authentication or interfering with OpenSSH appends.
            let pin = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            verify_stage(path, file, &pin)?;
            Ok(Self { pin })
        }

        fn exclusive(&self, path: &Path, mode: u32) -> io::Result<File> {
            let file = OpenOptions::new()
                .access_mode(mode)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            verify_stage(path, &self.pin, &file)?;
            Ok(file)
        }

        pub(in super::super) fn read(&self, path: &Path) -> io::Result<(File, Vec<u8>)> {
            let mut file = self.exclusive(path, GENERIC_READ)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok((file, bytes))
        }

        pub(in super::super) fn discard(&self, path: &Path) -> io::Result<()> {
            let file = self.exclusive(path, FILE_READ_ATTRIBUTES | DELETE)?;
            let info = FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: request deletion on the same verified, exclusively held
            // handle. Neither the filename nor its parent is resolved again.
            let ok = unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileDispositionInfo,
                    std::ptr::from_ref(&info).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        fs::{self, Metadata},
        io::Seek,
        os::unix::fs::MetadataExt,
    };

    fn identity(meta: &Metadata) -> io::Result<(u64, u64)> {
        if !meta.is_file() || meta.nlink() != 1 || meta.ino() == 0 {
            return Err(changed());
        }
        Ok((meta.dev(), meta.ino()))
    }

    impl Owner {
        pub(in super::super) fn capture(file: &File, path: &Path) -> io::Result<Self> {
            let owner = Self {
                pin: file.try_clone()?,
                directory: File::open(path.parent().ok_or_else(changed)?)?,
            };
            owner.verify(path)?;
            Ok(owner)
        }

        fn verify_directory(&self, path: &Path) -> io::Result<()> {
            let saved = self.directory.metadata()?;
            let actual = fs::symlink_metadata(path)?;
            if !actual.is_dir()
                || actual.mode() & 0o077 != 0
                || saved.dev() != actual.dev()
                || saved.ino() != actual.ino()
            {
                return Err(changed());
            }
            Ok(())
        }

        fn verify(&self, path: &Path) -> io::Result<Metadata> {
            self.verify_directory(path.parent().ok_or_else(changed)?)?;
            let meta = self.pin.metadata()?;
            if identity(&meta)? != identity(&fs::symlink_metadata(path)?)? {
                return Err(changed());
            }
            Ok(meta)
        }

        pub(in super::super) fn read(&self, path: &Path) -> io::Result<(File, Vec<u8>)> {
            let before = self.verify(path)?;
            // Read the original descriptor, never the object at a reused path.
            let mut file = self.pin.try_clone()?;
            file.rewind()?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            let after = self.verify(path)?;
            if before.len() != after.len()
                || before.modified()? != after.modified()?
                || before.ctime() != after.ctime()
                || before.ctime_nsec() != after.ctime_nsec()
            {
                return Err(changed());
            }
            Ok((file, bytes))
        }

        pub(in super::super) fn discard(&self, path: &Path) -> io::Result<()> {
            self.verify(path)?;
            // POSIX lacks a conditional unlink. Only clean our private stage
            // inside its original 0700 directory. Never remove other entries.
            fs::remove_file(path)?;
            let dir = path.parent().ok_or_else(changed)?;
            self.verify_directory(dir)?;
            fs::remove_dir(dir)
        }
    }
}
