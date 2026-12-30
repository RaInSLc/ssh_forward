//! A staging name identifies where we wrote, not what occupies that path now.
//! SFTP v3 REMOVE is unconditional. A prior STAT or even a full readback
//! cannot bind it to an object. Never issue a remove by path on rollback.
//! The same rule applies to directory trees and local platforms without a
//! guarded delete here. These callers surface the staging path to the user.
use std::{
    fs::{self, File},
    io,
    path::Path,
};

use super::Failure;

// A disappearing share may report NotFound for every path. Only allow
// "missing" (and thus a manual resend) while the parent is still accessible.
pub(super) fn probe_local_entry(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(()),
        Err(e)
            if e.kind() == io::ErrorKind::NotFound && !path.parent().is_some_and(Path::is_dir) =>
        {
            Err(io::Error::other(format!(
                "无法确认本地接收目录可用，请检查共享盘或目录（{e}）"
            )))
        }
        Err(e) => Err(e),
    }
}

// A local timeout does not disconnect SSH. Preserve inaccessible leftovers.
pub(super) fn local_temporary_may_remain(path: &Path) -> Result<bool, Failure> {
    match probe_local_entry(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("无法检查本地临时项，请确认接收目录可用后再核对（{e}）").into()),
    }
}

#[derive(Default)]
pub(super) enum Staging {
    #[default]
    Empty,
    Retain,
    #[cfg(windows)]
    Local(windows::Owned),
}

impl Staging {
    pub fn record_download(&mut self, _file: &File) {
        // Only a top-level file is eligible. Never descend into a directory
        // that could have been moved or replaced since creation.
        #[cfg(windows)]
        if matches!(self, Self::Empty)
            && let Some(owned) = windows::Owned::capture(_file)
        {
            *self = Self::Local(owned);
            return;
        }
        *self = Self::Retain;
    }

    pub fn record_bytes(&mut self, _digest: [u8; 32]) {
        #[cfg(windows)]
        if let Self::Local(owned) = self {
            owned.digest = Some(_digest);
        }
    }

    // Keep a deny-write handle across the last content check and the rename.
    // A separate identity check still guards against a change of name.
    pub fn protect_download(&self, _path: &Path) -> Result<Option<File>, String> {
        #[cfg(windows)]
        if let Self::Local(owned) = self {
            return owned.protect(_path).map(Some);
        }
        Ok(None)
    }

    pub fn check_path(&self, _path: &Path) -> Result<(), String> {
        #[cfg(windows)]
        if let Self::Local(owned) = self
            && !owned.matches_path(_path)
        {
            return Err("本地临时目标已变化或无法确认归属，未发布".into());
        }
        Ok(())
    }

    pub fn cleanup(&self, _path: &Path) -> bool {
        match self {
            Self::Empty => true,
            Self::Retain => false,
            #[cfg(windows)]
            Self::Local(owned) => owned.discard(_path),
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        fs::{File, OpenOptions},
        io::Read,
        mem::size_of,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::Path,
    };

    use sha2::{Digest, Sha256};
    use windows_sys::Win32::{
        Foundation::GENERIC_READ,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FileDispositionInfo,
            GetFileInformationByHandle, SetFileInformationByHandle,
        },
    };

    #[derive(PartialEq)]
    struct Identity {
        volume: u32,
        index: u64,
        created: u64,
    }

    fn identify(file: &File) -> Option<Identity> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file stays open; info is a properly sized writable result.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
                != 0
            || info.nNumberOfLinks != 1
        {
            return None;
        }
        let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
        let index = pair(info.nFileIndexHigh, info.nFileIndexLow);
        let time = info.ftCreationTime;
        let created = pair(time.dwHighDateTime, time.dwLowDateTime);
        (index != 0 && index != u64::MAX && created != 0).then_some(Identity {
            volume: info.dwVolumeSerialNumber,
            index,
            created,
        })
    }

    pub(in super::super) struct Owned {
        id: Identity,
        pub(super) digest: Option<[u8; 32]>,
    }

    impl Owned {
        pub(super) fn capture(file: &File) -> Option<Self> {
            Some(Self {
                id: identify(file)?,
                digest: Some(Sha256::digest([]).into()),
            })
        }

        pub(super) fn protect(&self, path: &Path) -> Result<File, String> {
            let file = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .map_err(|e| format!("无法锁定本地临时文件，未发布（{e}）"))?;
            if identify(&file).as_ref() != Some(&self.id) {
                return Err("本地临时目标已变化或无法确认归属，未发布".into());
            }
            Ok(file)
        }

        pub(super) fn matches_path(&self, path: &Path) -> bool {
            OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .ok()
                .and_then(|file| identify(&file))
                .as_ref()
                == Some(&self.id)
        }

        pub(super) fn discard(&self, path: &Path) -> bool {
            let Some(expected) = self.digest else {
                return false;
            };
            // Deny other writers and renames. Validate both the original file
            // identity and the bytes actually written, using this same handle.
            let Ok(mut file) = OpenOptions::new()
                .access_mode(GENERIC_READ | DELETE)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
            else {
                return false;
            };
            if identify(&file).as_ref() != Some(&self.id) {
                return false;
            }
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 32 * 1024];
            loop {
                match file.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => digest.update(&buffer[..n]),
                    Err(_) => return false,
                }
            }
            if <[u8; 32]>::from(digest.finalize()) != expected {
                return false;
            }
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: the verified handle is still live. The input pointer,
            // byte count and information class all describe FILE_DISPOSITION_INFO.
            unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileDispositionInfo,
                    (&raw const disposition).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                ) != 0
            }
        }
    }
}

#[cfg(test)]
#[test]
fn local_probe_is_read_only_and_does_not_treat_an_unavailable_parent_as_absence() {
    let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let part = folder.join("pending.part");
    let target = folder.join("saved");
    assert_ne!(
        probe_local_entry(&target).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let failure = local_temporary_may_remain(&part).unwrap_err();
    assert_eq!(failure.code, "failed");
    assert!(!failure.disconnected);
    fs::create_dir(&folder).unwrap();
    assert_eq!(
        probe_local_entry(&target).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(!local_temporary_may_remain(&part).unwrap());
    fs::write(&target, b"published").unwrap();
    fs::write(&part, b"independent").unwrap();
    assert!(local_temporary_may_remain(&part).unwrap());
    probe_local_entry(&target).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"published");
    assert_eq!(fs::read(&part).unwrap(), b"independent");
    fs::remove_file(target).unwrap();
    fs::remove_file(&part).unwrap();
    fs::create_dir(&part).unwrap();
    assert!(local_temporary_may_remain(&part).unwrap());
    fs::remove_dir(part).unwrap();
    fs::remove_dir(folder).unwrap();
}

#[cfg(all(windows, test))]
mod tests {
    use super::Staging;
    use sha2::{Digest, Sha256};
    use std::{fs, io::Write, path::PathBuf};
    use uuid::Uuid;

    fn stage() -> (Staging, PathBuf) {
        let path = std::env::temp_dir().join(format!("{}.part", Uuid::new_v4()));
        let mut file = fs::File::create_new(&path).unwrap();
        let mut staging = Staging::Empty;
        staging.record_download(&file);
        file.write_all(b"original").unwrap();
        file.sync_all().unwrap();
        staging.record_bytes(Sha256::digest(b"original").into());
        (staging, path)
    }

    #[test]
    fn single_file_protection_denies_edits_but_allows_the_final_move() {
        let (staging, path) = stage();
        let destination = path.with_extension("saved");
        let guard = staging.protect_download(&path).unwrap().unwrap();
        assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        staging.check_path(&path).unwrap();
        ssh_forward_ssh::files::publish_download(&path, &destination).unwrap();
        drop(guard);
        assert!(!path.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"original");
        fs::remove_file(destination).unwrap();
    }

    #[test]
    fn rollback_removes_only_the_verified_single_file() {
        let (staging, path) = stage();
        assert!(staging.check_path(&path).is_ok());
        assert!(staging.cleanup(&path));
        assert!(!path.exists());
    }

    #[test]
    fn even_a_byte_identical_replacement_does_not_belong_to_the_transfer() {
        let (staging, path) = stage();
        let other = path.with_extension("moved");
        fs::rename(&path, &other).unwrap();
        fs::write(&path, b"original").unwrap();
        assert!(staging.check_path(&path).is_err());
        assert!(staging.protect_download(&path).is_err());
        assert!(!staging.cleanup(&path));
        for file in [path, other] {
            assert_eq!(fs::read(&file).unwrap(), b"original");
            fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn preserve_in_place_edits_and_unverifiable_objects() {
        let (staging, path) = stage();
        assert!(!Staging::Retain.cleanup(&path));
        fs::write(&path, b"modified").unwrap();
        assert!(!staging.cleanup(&path));
        assert_eq!(fs::read(&path).unwrap(), b"modified");
        fs::remove_file(path).unwrap();
    }
}
