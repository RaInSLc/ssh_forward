use std::{fs, io, path::Path};

use crate::{ConfigError, SaveCondition};
#[cfg(any(not(windows), test))]
use std::path::PathBuf;

#[cfg(windows)]
#[path = "commit_windows.rs"]
mod windows;
#[cfg(windows)]
use windows::checked_replace;
#[cfg(windows)]
pub(super) use windows::ensure_reconciled;

pub(super) fn publish(
    path: &Path,
    staged: &Path,
    condition: SaveCondition<'_>,
) -> Result<(), ConfigError> {
    let result = match condition {
        SaveCondition::Unconditional => {
            fs::rename(staged, path).map_err(|source| replace_error(path, staged, source))
        }
        SaveCondition::MustNotExist => {
            create_only(staged, path).map_err(|source| ConfigError::Write {
                path: path.into(),
                source: if source.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::new(
                        source.kind(),
                        "目标配置文件在首次创建前已出现，已中止写入以保护外部文件",
                    )
                } else {
                    source
                },
            })
        }
        SaveCondition::MustMatchBytes(expected) => checked_replace(path, staged, expected),
    };
    // On a successful exchange the staged name can now contain the displaced original.
    if result.is_err()
        && !matches!(&result, Err(ConfigError::Recovery { recovery, .. }) if recovery == staged)
    {
        let _ = fs::remove_file(staged);
    }
    result
}

fn replace_error(path: &Path, staged: &Path, source: io::Error) -> ConfigError {
    ConfigError::Replace {
        temporary_path: staged.into(),
        path: path.into(),
        source,
    }
}

#[cfg(not(windows))]
fn checked_replace(path: &Path, staged: &Path, expected: &[u8]) -> Result<(), ConfigError> {
    match fs::read(path) {
        Ok(current) if current == expected => (),
        Err(source) if source.kind() != io::ErrorKind::NotFound => {
            return Err(ConfigError::Read {
                path: path.into(),
                source,
            });
        }
        _ => {
            return Err(ConfigError::Write {
                path: path.into(),
                source: io::Error::other("配置文件在提交替换前已被外部修改或移走，已中止覆盖"),
            });
        }
    }
    replace_and_verify(path, staged, expected)
}

// A second read before rename alone cannot detect a concurrent rename by another editor.
// Inspect the actual displaced file. Never roll it back over a possible third writer.
#[cfg(not(windows))]
fn replace_and_verify(path: &Path, staged: &Path, expected: &[u8]) -> Result<(), ConfigError> {
    let recovery = exchange(path, staged)?;
    let reason = match fs::read(&recovery) {
        Ok(actual) if actual == expected => match fs::remove_file(&recovery) {
            Ok(()) => return Ok(()),
            Err(error) => format!("原件一致，清理副本失败（{error}）"),
        },
        Ok(_) => "替换时原件已被外部修改，恢复文件包含该版本".to_owned(),
        Err(error) => format!("无法读取替换时的原件（{error}）"),
    };
    Err(ConfigError::Recovery {
        path: path.into(),
        recovery,
        reason,
    })
}

#[cfg(windows)]
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut s: Vec<u16> = path.as_os_str().encode_wide().collect();
    if s.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    s.push(0);
    Ok(s)
}

#[cfg(windows)]
fn create_only(staged: &Path, path: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let (from, to) = (wide(staged)?, wide(path)?);
    // SAFETY: both terminated paths live through the call. No REPLACE_EXISTING flag.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn create_only(staged: &Path, path: &Path) -> io::Result<()> {
    // Fail closed on filesystems without hard links. A check-then-rename may clobber a new file.
    fs::hard_link(staged, path)?;
    fs::remove_file(staged)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exchange(path: &Path, staged: &Path) -> Result<PathBuf, ConfigError> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let cpath = |p: &Path| {
        CString::new(p.as_os_str().as_bytes()).map_err(|e| replace_error(path, staged, e.into()))
    };
    let (a, b) = (cpath(path)?, cpath(staged)?);
    // SAFETY: both strings are NUL-terminated, the operation swaps two existing names.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    if result == -1 {
        return Err(replace_error(path, staged, io::Error::last_os_error()));
    }
    Ok(staged.to_path_buf())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn exchange(path: &Path, staged: &Path) -> Result<PathBuf, ConfigError> {
    Err(replace_error(
        path,
        staged,
        io::ErrorKind::Unsupported.into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_with_condition;

    pub(super) fn directory() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-save-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    #[cfg(not(windows))]
    fn conflicting_version_at_exchange_is_recoverable_byte_for_byte() {
        let dir = directory();
        let path = dir.join("config.json");
        let staged = dir.join("staged");
        fs::write(&path, b"expected").unwrap();
        fs::write(&staged, b"ours").unwrap();
        let original = fs::read(&path).unwrap();
        fs::write(&path, b"external").unwrap();
        let error = replace_and_verify(&path, &staged, &original).unwrap_err();
        let ConfigError::Recovery { recovery, .. } = error else {
            panic!("{error}")
        };
        assert_eq!(fs::read(path).unwrap(), b"ours");
        assert_eq!(fs::read(recovery).unwrap(), b"external");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn first_publish_cannot_clobber_and_clean_replace_leaves_no_copies() {
        let dir = directory();
        let path = dir.join("data");
        write_with_condition(&path, b"first", SaveCondition::MustNotExist).unwrap();
        assert!(write_with_condition(&path, b"second", SaveCondition::MustNotExist).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"first");
        write_with_condition(&path, b"next", SaveCondition::MustMatchBytes(b"first")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"next");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
