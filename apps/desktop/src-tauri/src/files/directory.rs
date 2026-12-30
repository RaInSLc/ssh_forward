use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use ssh_forward_ssh::files::{Attributes, Client, MAX_ENTRIES};

pub(super) const COLLISION: &str = "目标中已有同名项目，未覆盖。请更换目录或文件名";
pub(super) const LINKS: &str = "不传输链接、设备或其他特殊文件，请选择普通文件或目录";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Folder,
    File,
    Link,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: Option<u64>,
    pub modified: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stamp: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Listing {
    pub(super) path: String,
    parent: Option<String>,
    roots: Vec<String>,
    pub(super) entries: Vec<Entry>,
}

pub(super) fn safe_name(name: &str) -> Result<(), String> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["LPT", "COM"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    });
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || device
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return Err("名称为空、含不兼容字符或属于保留名称，请使用可在两端保存的名称".into());
    }
    Ok(())
}

pub(super) fn remote_path(path: &str) -> Result<(), String> {
    if !path.starts_with('/') || path.contains('\0') || path.len() > 32 * 1024 {
        return Err("请输入以 / 开头的远程绝对路径".into());
    }
    Ok(())
}

pub(super) fn child(dir: &str, name: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), name)
}

pub(super) fn text(path: &Path) -> Result<String, String> {
    let value = path.to_str().ok_or("无法识别本地路径编码")?;
    #[cfg(windows)]
    if let Some(unc) = value.strip_prefix(r"\\?\UNC\") {
        return Ok(format!(r"\\{unc}"));
    }
    #[cfg(windows)]
    let value = value.strip_prefix(r"\\?\").unwrap_or(value);
    Ok(value.into())
}

pub(super) fn local_dir(path: Option<&str>) -> Result<PathBuf, String> {
    let dir = match path {
        Some(s) => PathBuf::from(s),
        None => std::env::home_dir().ok_or("无法确定本地主目录，请输入路径")?,
    };
    if !dir.is_absolute() {
        return Err("请输入本地绝对路径".into());
    }
    #[cfg(windows)]
    if !matches!(
        dir.components().next(),
        Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::UNC(_, _))
    ) {
        return Err("请使用盘符或共享目录路径".into());
    }
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("无法打开本地目录（{e}）"))?;
    if !dir.is_dir() {
        return Err("本地路径不是目录".into());
    }
    Ok(dir)
}

#[cfg(windows)]
fn roots() -> Vec<String> {
    // SAFETY: this call takes no pointers. It returns a bit mask without opening devices.
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26u8)
        .filter(|index| mask & (1 << index) != 0)
        .map(|index| format!("{}:\\", (b'A' + index) as char))
        .collect()
}

#[cfg(not(windows))]
fn roots() -> Vec<String> {
    vec!["/".into()]
}

pub(super) fn local_entry(name: String, meta: &fs::Metadata) -> Entry {
    #[cfg(windows)]
    let link = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    };
    #[cfg(not(windows))]
    let link = meta.is_symlink();
    let kind = if link {
        Kind::Link
    } else if meta.is_dir() {
        Kind::Folder
    } else if meta.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    Entry {
        name,
        kind,
        size: (kind == Kind::File).then_some(meta.len()),
        // SMB directory enumeration and direct lookup can disagree by milliseconds
        // for folders. Their complete member list and contents are checked separately.
        // Preserve file precision as text so the WebView cannot round nanoseconds.
        stamp: modified
            .filter(|_| kind == Kind::File)
            .map(|d| d.as_nanos().to_string()),
        modified: modified.map(|d| d.as_secs()),
    }
}

// Opening the directory itself avoids stale name-based attributes on SMB
// after creating its children. Never follow a replacement junction or link.
#[cfg(windows)]
fn folder_attributes(path: &Path) -> io::Result<fs::Metadata> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?
        .metadata()
}

pub(super) fn local_metadata(path: &Path) -> io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    if meta.is_dir() {
        return folder_attributes(path);
    }
    Ok(meta)
}

pub(super) fn local_entries(dir: &Path) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir).map_err(|e| format!("读取本地目录失败（{e}）"))? {
        if entries.len() >= MAX_ENTRIES {
            return Err("本地目录超过 20,000 项，请输入更具体的路径".into());
        }
        let item = item.map_err(|e| e.to_string())?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| "目录中有非 UTF-8 文件名")?;
        let metadata = item.metadata();
        // On Windows, directory enumeration on SMB and direct lookup may
        // straddle a second. Use the transfer's non-following lookup for
        // folders as well. Keep file stamps at their original precision.
        #[cfg(windows)]
        let metadata = metadata.and_then(|meta| {
            if meta.is_dir() {
                folder_attributes(&item.path())
            } else {
                Ok(meta)
            }
        });
        let entry = match metadata {
            Ok(meta) => local_entry(name, &meta),
            Err(_) => Entry {
                name,
                kind: Kind::Other,
                size: None,
                modified: None,
                stamp: None,
            },
        };
        entries.push(entry);
    }
    Ok(entries)
}

pub(super) fn local(path: Option<&str>) -> Result<Listing, String> {
    let dir = local_dir(path)?;
    Ok(Listing {
        path: text(&dir)?,
        parent: dir.parent().map(text).transpose()?,
        roots: roots(),
        entries: local_entries(&dir)?,
    })
}

pub(super) fn remote_entry(name: String, attrs: Attributes) -> Entry {
    let kind = match attrs.mode.unwrap_or_default() & 0o170000 {
        0o040000 => Kind::Folder,
        0o100000 => Kind::File,
        0o120000 => Kind::Link,
        _ => Kind::Other,
    };
    Entry {
        name,
        kind,
        stamp: None,
        modified: attrs.mtime.map(u64::from),
        size: if kind == Kind::File { attrs.size } else { None },
    }
}

pub(super) fn remote_entries(client: &mut Client, dir: &str) -> Result<Vec<Entry>, String> {
    let mut seen = HashSet::new();
    client
        .list(dir)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(name, attrs)| {
            if !seen.insert(name.clone()) {
                return Err("服务器返回了重复文件名，请刷新后重试".into());
            }
            Ok(remote_entry(name, attrs))
        })
        .collect()
}

pub(super) fn remote(client: &mut Client, path: Option<&str>) -> Result<Listing, String> {
    if let Some(input) = path {
        remote_path(input)?;
    }
    let path = client
        .realpath(path.unwrap_or("."))
        .map_err(|e| e.to_string())?;
    let parent = if path == "/" {
        None
    } else {
        let up = path
            .trim_end_matches('/')
            .rsplit_once('/')
            .map_or("", |(s, _)| s);
        Some(if up.is_empty() {
            "/".into()
        } else {
            up.to_owned()
        })
    };
    Ok(Listing {
        entries: remote_entries(client, &path)?,
        path,
        parent,
        roots: Vec::new(),
    })
}

pub(super) fn absent<T>(result: io::Result<T>) -> Result<(), String> {
    match result {
        Ok(_) => Err(COLLISION.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn create_local_dir(path: &Path) -> io::Result<()> {
    let dir = fs::DirBuilder::new();
    #[cfg(unix)]
    let dir = {
        use std::os::unix::fs::DirBuilderExt;
        let mut dir = dir;
        dir.mode(0o700);
        dir
    };
    dir.create(path)
}

pub(super) fn mkdir_local(path: &Path) -> Result<(), String> {
    create_local_dir(path).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => COLLISION.to_owned(),
        _ => format!("本地新建目录失败（{e}）"),
    })
}
