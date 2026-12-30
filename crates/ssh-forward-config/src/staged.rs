//! Pin each candidate from exclusive creation through publication or rollback.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

#[cfg(not(windows))]
use std::fs;

use super::ConfigError;
#[cfg(windows)]
use super::windows;

pub(crate) struct Staged {
    pub(super) path: PathBuf,
    file: File,
}

impl Staged {
    pub(crate) fn create(path: &Path) -> Result<Self, ConfigError> {
        let mut options = OpenOptions::new();
        options.create_new(true).read(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::{
                Foundation::{GENERIC_READ, GENERIC_WRITE},
                Storage::FileSystem::DELETE,
            };
            // No other writer, rename or delete can interleave with this commit.
            options
                .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
                .share_mode(0);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let name = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4()));
        let file = options.open(&name).map_err(|source| ConfigError::Write {
            path: name.clone(),
            source,
        })?;
        Ok(Self { path: name, file })
    }

    #[cfg(not(windows))]
    pub(super) fn pin_original(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let original = Self {
            path: path.into(),
            file: options.open(path)?,
        };
        original.verify_name()?;
        Ok(original)
    }

    #[cfg(not(windows))]
    pub(super) fn verify_installed(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let installed = Self {
            path: path.into(),
            file: self.file.try_clone()?,
        };
        installed.verify(bytes, false)
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> Result<(), ConfigError> {
        let result = self
            .file
            .write_all(bytes)
            .and_then(|_| self.file.sync_all());
        self.finish_write(bytes, result)
    }

    fn finish_write(&self, bytes: &[u8], result: io::Result<()>) -> Result<(), ConfigError> {
        result.map_err(|source| {
            // A failed write may have created only a prefix of the payload.
            self.discard(bytes, true);
            ConfigError::Write {
                path: self.path.clone(),
                source,
            }
        })
    }

    #[cfg(windows)]
    fn verify_name(&self) -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };

        let current = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        crate::verify_stage(&self.path, &self.file, &current)
    }

    #[cfg(unix)]
    fn verify_name(&self) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let held = self.file.metadata()?;
        let current = fs::symlink_metadata(&self.path)?;
        if !held.is_file()
            || !current.is_file()
            || held.nlink() != 1
            || current.nlink() != 1
            || held.ino() == 0
            || (held.dev(), held.ino()) != (current.dev(), current.ino())
        {
            return Err(io::Error::other("暂存文件归属发生变化"));
        }
        Ok(())
    }

    #[cfg(not(any(windows, unix)))]
    fn verify_name(&self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn verify(&self, bytes: &[u8], partial: bool) -> io::Result<()> {
        let mut reader = &self.file;
        reader.rewind()?;
        let mut data = Vec::new();
        reader.take(bytes.len() as u64 + 1).read_to_end(&mut data)?;
        if !(data == bytes || (partial && bytes.starts_with(&data))) {
            return Err(io::Error::other("暂存内容已变化，未发布或清理"));
        }
        self.verify_name()
    }

    pub(super) fn install(&self, path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
        self.verify(bytes, false)?;
        #[cfg(windows)]
        {
            windows::rename_handle(&self.file, path, replace)
        }
        #[cfg(not(windows))]
        if replace {
            fs::rename(&self.path, path)
        } else {
            super::create_only(&self.path, path)
        }
    }

    // The stage name may now refer to somebody else's file, including after an
    // ambiguous network response. Never fall back to an unguarded path delete.
    pub(super) fn discard(&self, bytes: &[u8], partial: bool) {
        if self.verify(bytes, partial).is_err() {
            return;
        }
        #[cfg(windows)]
        let _ = windows::delete_on_close(&self.file);
        #[cfg(unix)]
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::{SaveCondition, publish, tests::directory};
    use super::*;

    fn replace_name(staged: &mut Staged, bytes: &[u8]) -> PathBuf {
        // The real Windows handle denies ordinary renames. Inject a mismatched
        // name at the handoff to exercise the independent identity check too.
        #[cfg(windows)]
        let kept = {
            let kept = staged.path.clone();
            staged.path = kept.with_extension("other");
            kept
        };
        #[cfg(not(windows))]
        let kept = {
            let kept = staged.path.with_extension("moved");
            fs::rename(&staged.path, &kept).unwrap();
            kept
        };
        fs::write(&staged.path, bytes).unwrap();
        kept
    }

    #[test]
    fn publish_and_rollback_check_identity_even_for_identical_replacement_bytes() {
        use SaveCondition::*;
        for (existing, condition, allowed) in [
            (false, MustNotExist, true),
            (true, MustNotExist, false),
            (true, MustMatchBytes(b"old"), true),
            (true, MustMatchBytes(b"stale"), false),
            (true, Unconditional, true),
        ] {
            for replacement in [None, Some(b"alt"), Some(b"new")] {
                let dir = directory();
                let path = dir.join("known_hosts");
                if existing {
                    fs::write(&path, b"old").unwrap();
                }
                let mut staged = Staged::create(&path).unwrap();
                staged.write(b"new").unwrap();
                let kept = replacement.map(|value| replace_name(&mut staged, value));
                let name = staged.path.clone();
                let result = publish(&path, &staged, condition, b"new");
                drop(staged);
                let expected = allowed && replacement.is_none();
                assert_eq!(
                    result.is_ok(),
                    expected,
                    "{condition:?}, {replacement:?}, {result:?}"
                );
                if let Some(value) = replacement {
                    assert_eq!(fs::read(&name).unwrap(), value);
                    assert_eq!(fs::read(kept.unwrap()).unwrap(), b"new");
                } else {
                    assert!(!name.exists());
                }
                if expected {
                    assert_eq!(fs::read(&path).unwrap(), b"new");
                } else if existing {
                    assert_eq!(fs::read(&path).unwrap(), b"old");
                } else {
                    assert!(!path.exists());
                }
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    #[test]
    fn failed_write_or_sync_discards_only_the_owned_candidate() {
        for written in [b"n".as_slice(), b"new"] {
            for replaced in [false, true] {
                let dir = directory();
                let path = dir.join("config.json");
                let mut staged = Staged::create(&path).unwrap();
                staged.file.write_all(written).unwrap();
                let original = replaced.then(|| replace_name(&mut staged, written));
                let name = staged.path.clone();
                assert!(
                    staged
                        .finish_write(b"new", Err(io::Error::other("test failure")))
                        .is_err()
                );
                drop(staged);
                if let Some(kept) = original {
                    assert_eq!(fs::read(kept).unwrap(), written);
                    assert_eq!(fs::read(name).unwrap(), written);
                } else {
                    assert!(!name.exists());
                }
                assert!(!path.exists());
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    #[test]
    fn modified_bytes_on_the_original_object_are_not_published_or_deleted() {
        let dir = directory();
        let path = dir.join("config.json");
        let mut staged = Staged::create(&path).unwrap();
        staged.write(b"new").unwrap();
        staged.file.rewind().unwrap();
        staged.file.write_all(b"alt").unwrap();
        let name = staged.path.clone();
        assert!(publish(&path, &staged, SaveCondition::MustNotExist, b"new").is_err());
        drop(staged);
        assert!(!path.exists());
        assert_eq!(fs::read(name).unwrap(), b"alt");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn stage_handle_prevents_overwrite_or_rename_until_publication() {
        let dir = directory();
        let path = dir.join("config.json");
        let mut staged = Staged::create(&path).unwrap();
        for after_sync in [false, true] {
            if after_sync {
                staged.write(b"new").unwrap();
            }
            assert!(fs::write(&staged.path, b"alt").is_err());
            assert!(fs::rename(&staged.path, dir.join("moved")).is_err());
        }
        publish(&path, &staged, SaveCondition::MustNotExist, b"new").unwrap();
        drop(staged);
        assert_eq!(fs::read(path).unwrap(), b"new");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn same_directory_alias_prevents_publication_and_discard() {
        let dir = directory();
        let path = dir.join("config.json");
        let alias = dir.join("alias");
        let mut staged = Staged::create(&path).unwrap();
        staged.write(b"new").unwrap();
        let name = staged.path.clone();
        match fs::hard_link(&name, &alias) {
            Ok(()) => {
                assert!(publish(&path, &staged, SaveCondition::MustNotExist, b"new").is_err());
                drop(staged);
                assert!(!path.exists());
                assert_eq!(fs::read(&name).unwrap(), b"new");
                assert_eq!(fs::read(&alias).unwrap(), b"new");
            }
            Err(error) => {
                // Exclusive NT handles can prevent the link itself.
                assert!(
                    matches!(
                        error.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
                    ) || cfg!(windows) && error.raw_os_error() == Some(32),
                    "{error}"
                );
                drop(staged);
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
