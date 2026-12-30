#[cfg(any(not(windows), test))]
use std::{fs, path::PathBuf};
use std::{io, path::Path};

use crate::{ConfigError, SaveCondition};

#[path = "staged.rs"]
mod staged;
pub(super) use staged::Staged;
#[cfg(windows)]
#[path = "commit_windows.rs"]
mod windows;
#[cfg(windows)]
use windows::checked_replace;
#[cfg(windows)]
pub(super) use windows::ensure_reconciled;

pub(super) fn publish(
    path: &Path,
    staged: &Staged,
    condition: SaveCondition<'_>,
    bytes: &[u8],
) -> Result<(), ConfigError> {
    let result = match condition {
        SaveCondition::Unconditional => staged
            .install(path, bytes, true)
            .map_err(|source| replace_error(path, &staged.path, source)),
        SaveCondition::MustNotExist => {
            staged
                .install(path, bytes, false)
                .map_err(|source| ConfigError::Write {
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
        SaveCondition::MustMatchBytes(expected) => checked_replace(path, staged, expected, bytes),
    };
    // A recovery error can follow a successful rename. Never discard the
    // published object or a displaced original, even after an ambiguous reply.
    if result.is_err() && !matches!(&result, Err(ConfigError::Recovery { .. })) {
        staged.discard(bytes, false);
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
fn checked_replace(
    path: &Path,
    staged: &Staged,
    expected: &[u8],
    bytes: &[u8],
) -> Result<(), ConfigError> {
    let original = Staged::pin_original(path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            ConfigError::Write {
                path: path.into(),
                source: io::Error::other("配置文件在提交替换前已被移走，已中止覆盖"),
            }
        } else {
            ConfigError::Read {
                path: path.into(),
                source,
            }
        }
    })?;
    original
        .verify(expected, false)
        .map_err(|_| ConfigError::Write {
            path: path.into(),
            source: io::Error::other("配置文件在提交替换前已被外部修改或移走，已中止覆盖"),
        })?;
    staged
        .verify(bytes, false)
        .map_err(|source| replace_error(path, &staged.path, source))?;
    replace_and_verify(path, staged, bytes, original, expected)
}

// Check both identities after the exchange. A concurrent editor can replace the
// original with identical bytes. Leave that object in recovery for inspection.
#[cfg(not(windows))]
fn replace_and_verify(
    path: &Path,
    staged: &Staged,
    bytes: &[u8],
    mut original: Staged,
    expected: &[u8],
) -> Result<(), ConfigError> {
    let recovery = exchange(path, &staged.path)?;
    original.path.clone_from(&recovery);
    let verified = staged
        .verify_installed(path, bytes)
        .and_then(|_| original.verify(expected, false));
    let reason = match verified {
        Ok(()) => match fs::remove_file(&recovery) {
            Ok(()) => return Ok(()),
            Err(error) => format!("原件一致，清理副本失败（{error}）"),
        },
        Err(error) => format!("交换后文件身份或内容不符，已保留恢复文件（{error}）"),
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn create_only(staged: &Path, path: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(staged.as_os_str().as_bytes())?;
    let to = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: both terminated paths are live. Move without replacing a winner;
    // a hard-link followed by a separate unlink could remove a reused name.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn create_only(_staged: &Path, _path: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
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
        for new_contents in [b"external", b"expected"] {
            let dir = directory();
            let path = dir.join("config.json");
            fs::write(&path, b"expected").unwrap();
            let original = Staged::pin_original(&path).unwrap();
            let mut staged = Staged::create(&path).unwrap();
            staged.write(b"ours").unwrap();
            fs::rename(&path, dir.join("moved")).unwrap();
            fs::write(&path, new_contents).unwrap();
            let error =
                replace_and_verify(&path, &staged, b"ours", original, b"expected").unwrap_err();
            let ConfigError::Recovery { recovery, .. } = error else {
                panic!("{error}")
            };
            assert_eq!(fs::read(path).unwrap(), b"ours");
            assert_eq!(fs::read(recovery).unwrap(), new_contents);
            assert_eq!(fs::read(dir.join("moved")).unwrap(), b"expected");
            fs::remove_dir_all(dir).unwrap();
        }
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
