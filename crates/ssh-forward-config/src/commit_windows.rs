//! Windows shares cannot reliably implement a byte-conditional ReplaceFileW.
//! Keep the verified file handle open without sharing WRITE or DELETE. Both
//! namespace changes are create-only, including the error recovery path.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    mem::{offset_of, size_of, size_of_val},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_RENAME_INFO, FILE_SHARE_READ, FileDispositionInfo, FileRenameInfo,
        SetFileInformationByHandle,
    },
};

use super::{ConfigError, Staged, replace_error, wide};

fn previous(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".ssh-forward-previous.bak");
    path.with_file_name(name)
}

/// A crash between the two renames must never be treated as a new, empty config.
pub(crate) fn ensure_reconciled(path: &Path) -> Result<(), ConfigError> {
    let recovery = previous(path);
    match fs::symlink_metadata(&recovery) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ConfigError::Read {
            path: recovery,
            source,
        }),
        Ok(_) => Err(ConfigError::Recovery {
            path: path.into(),
            recovery,
            reason: "发现上次操作保留的原件，核对并移走恢复文件后再保存".into(),
        }),
    }
}

pub(super) fn rename_handle(file: &File, path: &Path, replace: bool) -> io::Result<()> {
    let name = wide(&std::path::absolute(path)?)?;
    let bytes = size_of::<FILE_RENAME_INFO>() + size_of_val(name.as_slice());
    let length = u32::try_from(bytes).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let ptr = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: usize storage provides pointer alignment and room for the complete
    // trailing UTF-16 array including NUL. Root stays zero. Only unconditional saves replace.
    // The API takes the byte length excluding the terminator. All buffers outlive it.
    let ok = unsafe {
        (*ptr).Anonymous.ReplaceIfExists = replace;
        (*ptr).FileNameLength = (size_of_val(name.as_slice()) - 2) as u32;
        let target = storage
            .as_mut_ptr()
            .cast::<u8>()
            .add(offset_of!(FILE_RENAME_INFO, FileName));
        std::ptr::copy_nonoverlapping(name.as_ptr(), target.cast::<u16>(), name.len());
        SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfo, ptr.cast(), length)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn delete_on_close(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: info is initialized, correctly sized, and the original handle is still open.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn lock_original(path: &Path, expected: &[u8]) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("仅能条件保存常规文件，请选择实际文件路径"));
    }
    let mut data = Vec::new();
    file.by_ref()
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut data)?;
    if data != expected {
        return Err(io::Error::other("原件已被外部修改，已中止覆盖"));
    }
    Ok(file)
}

pub(super) fn checked_replace(
    path: &Path,
    staged: &Staged,
    expected: &[u8],
    bytes: &[u8],
) -> Result<(), ConfigError> {
    staged
        .verify(bytes, false)
        .map_err(|source| replace_error(path, &staged.path, source))?;
    let original = lock_original(path, expected).map_err(|source| ConfigError::Write {
        path: path.into(),
        source,
    })?;
    publish_locked(path, staged, bytes, &original, || {})
}

fn publish_locked(
    path: &Path,
    staged: &Staged,
    bytes: &[u8],
    original: &File,
    after_move: impl FnOnce(),
) -> Result<(), ConfigError> {
    let recovery = previous(path);
    rename_handle(original, &recovery, false)
        .map_err(|source| replace_error(path, &staged.path, source))?;
    after_move();
    if let Err(source) = staged.install(path, bytes, false) {
        // Never roll back over another editor that has already published a new file.
        if let Err(restore) = rename_handle(original, path, false) {
            return Err(ConfigError::Recovery {
                path: path.into(),
                recovery,
                reason: format!("发布失败（{source}），原位恢复被拒绝（{restore}）"),
            });
        }
        return Err(replace_error(path, &staged.path, source));
    }
    delete_on_close(original).map_err(|error| ConfigError::Recovery {
        path: path.into(),
        recovery,
        reason: format!("新文件已保存，清理原件失败（{error}）"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SaveCondition, write_with_condition};

    #[test]
    fn lock_prevents_external_replacement_and_writes() {
        let dir = super::super::tests::directory();
        let path = dir.join("config.json");
        let external = dir.join("external");
        fs::write(&path, b"first").unwrap();
        fs::write(&external, b"outside").unwrap();
        assert!(lock_original(&path, b"stale").is_err());
        let held = lock_original(&path, b"first").unwrap();
        assert!(fs::write(&path, b"race").is_err());
        assert!(fs::rename(&external, &path).is_err());
        drop(held);
        assert_eq!(fs::read(path).unwrap(), b"first");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn third_writer_wins_and_original_is_recoverable() {
        let dir = super::super::tests::directory();
        let path = dir.join("config.json");
        let mut staged = Staged::create(&path).unwrap();
        fs::write(&path, b"first").unwrap();
        staged.write(b"second").unwrap();
        let held = lock_original(&path, b"first").unwrap();
        let err = publish_locked(&path, &staged, b"second", &held, || {
            fs::write(&path, b"third").unwrap();
        })
        .unwrap_err();
        drop(held);
        drop(staged);
        assert!(matches!(err, ConfigError::Recovery { .. }));
        assert_eq!(fs::read(&path).unwrap(), b"third");
        assert_eq!(fs::read(previous(&path)).unwrap(), b"first");
        fs::remove_file(&path).unwrap();
        assert!(crate::load(&path).is_err());
        assert!(write_with_condition(&path, b"new", SaveCondition::MustNotExist).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_publish_restores_when_no_third_writer() {
        let dir = super::super::tests::directory();
        let path = dir.join("config.json");
        fs::write(&path, b"first").unwrap();
        let mut staged = Staged::create(&path).unwrap();
        staged.write(b"new").unwrap();
        let held = lock_original(&path, b"first").unwrap();
        // Force verification failure after the original was moved aside.
        assert!(publish_locked(&path, &staged, b"mismatch", &held, || {}).is_err());
        drop(held);
        drop(staged);
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert!(!previous(&path).exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
