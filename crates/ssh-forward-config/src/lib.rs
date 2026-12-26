mod browser;
mod model;
mod validation;

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde_json::Value;

pub use browser::parse_browser_access;
pub use model::*;
pub use validation::{ConfigError, listen_addresses_conflict, validate, validate_custom_options};

pub const CONFIG_VERSION: u32 = 2;
static TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// 生成可安全分享的配置副本：清除凭据、私钥路径、代理命令与自定义选项等敏感字段。
pub fn sanitize_for_sharing(config: &Config) -> Config {
    let mut sanitized = config.clone();
    for host in &mut sanitized.hosts {
        host.auth = Auth::default();
        host.certificate_file = None;
        host.proxy_command = None;
        host.custom_options.clear();
    }
    for tunnel in &mut sanitized.tunnels {
        tunnel.browser_path = None;
        tunnel.custom_options.clear();
        tunnel.auto_start = false;
        tunnel.auto_open_browser = false;
    }
    sanitized
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    if !path.exists() {
        return Ok(Config::default());
    }

    let content = fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let value: Value = serde_json::from_str(&content).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    let value = migrate(value)?;
    let config: Config = serde_json::from_value(value).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    validate(&config)?;
    Ok(config)
}

#[derive(Clone, Copy, Debug)]
pub enum SaveCondition<'a> {
    Unconditional,
    MustNotExist,
    MustMatchBytes(&'a [u8]),
}

pub fn save(path: &Path, config: &Config) -> Result<(), ConfigError> {
    save_with_condition(path, config, SaveCondition::Unconditional)
}

/// 在完成临时文件写入与落盘同步后、执行最终原子替换前的提交边界再次核对原件字节，
/// 缩小不遵守 `ConfigLock` 的外部修改并发窗口。
pub fn save_with_baseline(
    path: &Path,
    config: &Config,
    expected_bytes: Option<&[u8]>,
) -> Result<(), ConfigError> {
    let condition = match expected_bytes {
        Some(bytes) => SaveCondition::MustMatchBytes(bytes),
        None => SaveCondition::Unconditional,
    };
    save_with_condition(path, config, condition)
}

pub fn save_with_condition(
    path: &Path,
    config: &Config,
    condition: SaveCondition<'_>,
) -> Result<(), ConfigError> {
    validate(config)?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|source| ConfigError::CreateDirectory {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let serialized = serde_json::to_vec_pretty(config).expect("config serialization cannot fail");
    let (temporary_path, mut temporary) = create_temporary(path)?;
    let result = (|| {
        temporary
            .write_all(&serialized)
            .and_then(|_| temporary.write_all(b"\n"))
            .and_then(|_| temporary.sync_all())
            .map_err(|source| ConfigError::Write {
                path: temporary_path.clone(),
                source,
            })?;
        drop(temporary);
        match condition {
            SaveCondition::Unconditional => {
                fs::rename(&temporary_path, path).map_err(|source| ConfigError::Replace {
                    temporary_path: temporary_path.clone(),
                    path: path.to_path_buf(),
                    source,
                })?;
            }
            SaveCondition::MustNotExist => match fs::hard_link(&temporary_path, path) {
                Ok(()) => {
                    let _ = fs::remove_file(&temporary_path);
                }
                Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(ConfigError::Write {
                        path: path.to_path_buf(),
                        source: std::io::Error::new(
                            std::io::ErrorKind::AlreadyExists,
                            "目标配置文件在首次创建前已出现，已中止写入以保护外部文件",
                        ),
                    });
                }
                Err(source) if source.kind() == std::io::ErrorKind::Unsupported => {
                    match fs::symlink_metadata(path) {
                        Err(meta_err) if meta_err.kind() == std::io::ErrorKind::NotFound => {
                            fs::rename(&temporary_path, path).map_err(|err| {
                                ConfigError::Replace {
                                    temporary_path: temporary_path.clone(),
                                    path: path.to_path_buf(),
                                    source: err,
                                }
                            })?;
                        }
                        Ok(_) => {
                            return Err(ConfigError::Write {
                                path: path.to_path_buf(),
                                source: std::io::Error::new(
                                    std::io::ErrorKind::AlreadyExists,
                                    "目标配置文件在首次创建前已出现，已中止写入以保护外部文件",
                                ),
                            });
                        }
                        Err(meta_err) => {
                            return Err(ConfigError::Read {
                                path: path.to_path_buf(),
                                source: meta_err,
                            });
                        }
                    }
                }
                Err(source) => {
                    return Err(ConfigError::Replace {
                        temporary_path: temporary_path.clone(),
                        path: path.to_path_buf(),
                        source,
                    });
                }
            },
            SaveCondition::MustMatchBytes(expected) => {
                let current = match fs::read(path) {
                    Ok(bytes) => Some(bytes),
                    Err(source) if source.kind() == std::io::ErrorKind::NotFound => None,
                    Err(source) => {
                        return Err(ConfigError::Read {
                            path: path.to_path_buf(),
                            source,
                        });
                    }
                };
                if current.as_deref() != Some(expected) {
                    return Err(ConfigError::Write {
                        path: path.to_path_buf(),
                        source: std::io::Error::other(
                            "配置文件在提交替换前已被外部修改或移走，已中止覆盖",
                        ),
                    });
                }
                fs::rename(&temporary_path, path).map_err(|source| ConfigError::Replace {
                    temporary_path: temporary_path.clone(),
                    path: path.to_path_buf(),
                    source,
                })?;
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}

fn create_temporary(path: &Path) -> Result<(PathBuf, fs::File), ConfigError> {
    for _ in 0..32 {
        let sequence = TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary_path =
            path.with_extension(format!("json.{}.{sequence}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temporary_path) {
            Ok(file) => return Ok((temporary_path, file)),
            Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(ConfigError::Write {
                    path: temporary_path,
                    source,
                });
            }
        }
    }
    Err(ConfigError::Write {
        path: path.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "cannot reserve temporary config file",
        ),
    })
}

/// 跨进程配置文件锁。
///
/// 读改写（load → 修改 → save）必须在同一把锁内完成，否则两个进程或两个应用实例
/// 会互相覆盖。锁在 `Drop` 时释放，因此 guard 的生命周期必须覆盖整个读改写过程。
pub struct ConfigLock {
    file: fs::File,
}

impl ConfigLock {
    pub fn acquire(path: &Path) -> Result<Self, ConfigError> {
        let lock_path = lock_path(path);
        if let Some(parent) = lock_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|source| ConfigError::CreateDirectory {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| ConfigError::Lock {
                path: lock_path.clone(),
                source,
            })?;
        file.lock().map_err(|source| ConfigError::Lock {
            path: lock_path,
            source,
        })?;
        Ok(Self { file })
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "config.json".into());
    name.push(".lock");
    path.with_file_name(name)
}

/// 把任意历史版本的配置文档升级到 [`CONFIG_VERSION`]。
fn migrate(value: Value) -> Result<Value, ConfigError> {
    let mut value = value;
    if !value.is_object() {
        return Err(ConfigError::Validation(
            "configuration root must be a JSON object".into(),
        ));
    }

    let found = match value.get("version") {
        None => 1,
        Some(version) => version.as_u64().ok_or_else(|| {
            ConfigError::Validation("configuration version must be a positive integer".into())
        })?,
    };
    if found == 0 {
        return Err(ConfigError::Validation(
            "configuration version must be a positive integer".into(),
        ));
    }
    if found > u64::from(CONFIG_VERSION) {
        return Err(ConfigError::UnsupportedVersion {
            found: found.min(u64::from(u32::MAX)) as u32,
            supported: CONFIG_VERSION,
        });
    }

    if found < 2 {
        apply_v1_to_v2(&mut value);
    }

    value["version"] = Value::from(CONFIG_VERSION);
    Ok(value)
}

/// v1 → v2：`settings.strict_host_key_checking: bool` 拆分为三态 `settings.host_key_policy`。
///
/// `true` 映射为 `accept_new`（保持 v1 的默认行为），`false` 映射为 `insecure`
/// （忠实保留原有的"不校验"语义，界面上会明确标注为风险项）。
fn apply_v1_to_v2(value: &mut Value) {
    let Some(settings) = value.get_mut("settings").and_then(Value::as_object_mut) else {
        return;
    };
    let policy = match settings.remove("strict_host_key_checking") {
        Some(Value::Bool(false)) => "insecure",
        _ => "accept_new",
    };
    settings.insert("host_key_policy".into(), Value::String(policy.into()));
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
