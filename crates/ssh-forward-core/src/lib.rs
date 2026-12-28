mod runtime;

use std::path::Path;

use ssh_forward_config::{
    Auth, AuthType, Config, ConfigError, ConfigLock, Endpoint, Host, SaveCondition, Tunnel,
    TunnelType, listen_addresses_conflict, load, save_with_condition,
};
use ssh_forward_ssh::{ForwardSpec, OpenSshForward, SshError};
use thiserror::Error;
use uuid::Uuid;

pub use runtime::{
    RuntimePaths, app_data_dir, known_hosts_path, sanitize_file_stem, tunnel_log_path,
};

#[derive(Debug, Error)]
pub enum CoreError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Ssh(#[from] SshError),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    AlreadyExists(String),
    /// 操作与当前状态冲突（例如服务器仍有关联 Tunnel）。
    #[error("{0}")]
    Conflict(String),
    /// 目标被显式禁用。
    #[error("{0}")]
    Disabled(String),
    /// 缺少完成操作所需的凭据。
    #[error("{0}")]
    CredentialMissing(String),
    /// 输入本身不合法。
    #[error("{0}")]
    Invalid(String),
}

/// 新建或编辑服务器时的认证输入。
///
/// `Password` 的密文由调用方（掌握平台加密能力的壳层）生成；传 `None`
/// 表示沿用配置中已有的密文，从而避免编辑其它字段时要求用户重新输入密码。
#[derive(Debug, Clone)]
pub enum AuthInput {
    SshAgent,
    PrivateKey { path: String },
    Password { encrypted_password: Option<String> },
}

/// 服务器的完整写入意图。
///
/// 所有字段都必须显式给出，避免"表单没有渲染这个字段"被误解成"清空这个字段"。
#[derive(Debug, Clone)]
pub struct HostDraft {
    pub name: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthInput,
    pub jump_host_id: Option<String>,
    pub proxy_command: Option<String>,
    pub identities_only: Option<bool>,
    pub certificate_file: Option<String>,
    pub compression: Option<bool>,
    pub custom_options: Vec<String>,
    pub enabled: bool,
}

/// 转发的完整写入意图。
#[derive(Debug, Clone)]
pub struct TunnelDraft {
    pub name: String,
    pub host_name: String,
    pub kind: TunnelType,
    pub local: Endpoint,
    pub remote: Option<Endpoint>,
    pub gateway_ports: bool,
    pub custom_options: Vec<String>,
    pub auto_start: bool,
    pub auto_reconnect: bool,
    pub auto_open_browser: bool,
    pub browser_path: Option<String>,
    pub enabled: bool,
}

/// 启动转发的运行期选项，由壳层提供平台相关路径与凭据。
#[derive(Debug, Clone, Default)]
pub struct StartOptions<'a> {
    /// 应用私有 known_hosts 文件，避免污染用户主目录下的同名文件。
    pub known_hosts: Option<&'a Path>,
    /// OpenSSH stderr 的落盘路径。
    pub log_path: Option<&'a Path>,
}

fn clean(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

fn same_connection_identity(existing: &Host, draft: &HostDraft) -> bool {
    existing.hostname == draft.hostname
        && existing.port == draft.port
        && existing.username == draft.username
        && existing.jump_host_id == clean(draft.jump_host_id.clone())
        && existing.proxy_command == clean(draft.proxy_command.clone())
}

fn resolve_auth(
    input: &AuthInput,
    existing: Option<&Host>,
    draft: &HostDraft,
) -> Result<Auth, CoreError> {
    match input {
        AuthInput::SshAgent => Ok(Auth::default()),
        AuthInput::PrivateKey { path } => {
            if path.trim().is_empty() {
                return Err(CoreError::Invalid("私钥认证需要提供私钥路径".into()));
            }
            Ok(Auth {
                kind: AuthType::PrivateKey,
                private_key: Some(path.clone()),
                credential_id: None,
                encrypted_password: None,
            })
        }
        AuthInput::Password { encrypted_password } => {
            let encrypted = match encrypted_password
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                Some(value) => value.to_owned(),
                None => existing
                    .filter(|host| {
                        host.auth.kind == AuthType::Password
                            && same_connection_identity(host, draft)
                    })
                    .and_then(|host| host.auth.encrypted_password.clone())
                    .ok_or_else(|| CoreError::CredentialMissing("密码认证需要输入密码".into()))?,
            };
            Ok(Auth {
                kind: AuthType::Password,
                private_key: None,
                credential_id: None,
                encrypted_password: Some(encrypted),
            })
        }
    }
}

/// 在给定配置上新建（`original_name` 为 `None`）或编辑服务器，不读写磁盘。
pub fn upsert_host_in_config(
    config: &mut Config,
    original_name: Option<&str>,
    draft: HostDraft,
) -> Result<Host, CoreError> {
    let index = match original_name {
        Some(name) => Some(
            config
                .hosts
                .iter()
                .position(|host| host.name == name)
                .ok_or_else(|| CoreError::NotFound(format!("host '{name}' was not found")))?,
        ),
        None => None,
    };

    let duplicated = config
        .hosts
        .iter()
        .enumerate()
        .any(|(position, host)| host.name == draft.name && Some(position) != index);
    if duplicated {
        return Err(CoreError::AlreadyExists(format!(
            "host named '{}' already exists",
            draft.name
        )));
    }

    let id = index
        .map(|position| config.hosts[position].id.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let auth = {
        let existing = index.map(|position| &config.hosts[position]);
        resolve_auth(&draft.auth, existing, &draft)?
    };

    let host = Host {
        id,
        name: draft.name,
        hostname: draft.hostname,
        port: draft.port,
        username: draft.username,
        auth,
        jump_host_id: clean(draft.jump_host_id),
        proxy_command: clean(draft.proxy_command),
        identities_only: draft.identities_only,
        certificate_file: clean(draft.certificate_file),
        compression: draft.compression,
        custom_options: draft.custom_options,
        enabled: draft.enabled,
    };

    match index {
        Some(position) => config.hosts[position] = host.clone(),
        None => config.hosts.push(host.clone()),
    }
    Ok(host)
}

fn mutate_locked_config<T>(
    path: &Path,
    mutate: impl FnOnce(&mut Config) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let _guard = ConfigLock::acquire(path)?;
    let initial_bytes = match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(CoreError::Config(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            }));
        }
    };
    let mut config = load(path)?;
    let value = mutate(&mut config)?;
    let condition = match initial_bytes.as_deref() {
        Some(bytes) => SaveCondition::MustMatchBytes(bytes),
        None => SaveCondition::MustNotExist,
    };
    save_with_condition(path, &config, condition)?;
    Ok(value)
}

/// 新建（`original_name` 为 `None`）或编辑服务器。
///
/// 整个过程在同一把跨进程文件锁内完成，避免并发写入互相覆盖。
pub fn upsert_host(
    path: &Path,
    original_name: Option<&str>,
    draft: HostDraft,
) -> Result<Host, CoreError> {
    mutate_locked_config(path, |config| {
        upsert_host_in_config(config, original_name, draft)
    })
}

/// 在给定配置上删除服务器，不读写磁盘。
pub fn remove_host_in_config(config: &mut Config, name: &str) -> Result<(), CoreError> {
    let position = config
        .hosts
        .iter()
        .position(|host| host.name == name)
        .ok_or_else(|| CoreError::NotFound(format!("host '{name}' was not found")))?;
    let host_id = config.hosts[position].id.clone();
    if config
        .tunnels
        .iter()
        .any(|tunnel| tunnel.host_id == host_id)
    {
        return Err(CoreError::Conflict(format!(
            "host '{name}' still has tunnels; remove them first"
        )));
    }
    config.hosts.remove(position);
    Ok(())
}

pub fn remove_host(path: &Path, name: &str) -> Result<(), CoreError> {
    mutate_locked_config(path, |config| remove_host_in_config(config, name))
}

/// 在给定配置上新建（`original_name` 为 `None`）或编辑转发，不读写磁盘。
pub fn upsert_tunnel_in_config(
    config: &mut Config,
    original_name: Option<&str>,
    draft: TunnelDraft,
) -> Result<Tunnel, CoreError> {
    let index = match original_name {
        Some(name) => Some(
            config
                .tunnels
                .iter()
                .position(|tunnel| tunnel.name == name)
                .ok_or_else(|| CoreError::NotFound(format!("tunnel '{name}' was not found")))?,
        ),
        None => None,
    };

    let duplicated = config
        .tunnels
        .iter()
        .enumerate()
        .any(|(position, tunnel)| tunnel.name == draft.name && Some(position) != index);
    if duplicated {
        return Err(CoreError::AlreadyExists(format!(
            "tunnel named '{}' already exists",
            draft.name
        )));
    }

    let host_id = config
        .hosts
        .iter()
        .find(|host| host.name == draft.host_name)
        .ok_or_else(|| CoreError::NotFound(format!("host '{}' was not found", draft.host_name)))?
        .id
        .clone();

    let id = index
        .map(|position| config.tunnels[position].id.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let tunnel = Tunnel {
        id,
        name: draft.name,
        host_id,
        kind: draft.kind,
        local: draft.local,
        remote: draft.remote,
        gateway_ports: draft.gateway_ports,
        custom_options: draft.custom_options,
        auto_start: draft.auto_start,
        auto_reconnect: draft.auto_reconnect,
        auto_open_browser: draft.auto_open_browser,
        browser_path: clean(draft.browser_path),
        enabled: draft.enabled,
    };

    if tunnel.kind != TunnelType::Remote
        && config
            .tunnels
            .iter()
            .enumerate()
            .any(|(position, existing)| {
                Some(position) != index
                    && existing.enabled
                    && existing.kind != TunnelType::Remote
                    && existing.local.port == tunnel.local.port
                    && listen_addresses_conflict(&existing.local.host, &tunnel.local.host)
            })
    {
        return Err(CoreError::Conflict(format!(
            "local address {}:{} conflicts with another tunnel",
            tunnel.local.host, tunnel.local.port
        )));
    }

    match index {
        Some(position) => config.tunnels[position] = tunnel.clone(),
        None => config.tunnels.push(tunnel.clone()),
    }
    Ok(tunnel)
}

/// 新建（`original_name` 为 `None`）或编辑转发。
pub fn upsert_tunnel(
    path: &Path,
    original_name: Option<&str>,
    draft: TunnelDraft,
) -> Result<Tunnel, CoreError> {
    mutate_locked_config(path, |config| {
        upsert_tunnel_in_config(config, original_name, draft)
    })
}

/// 在给定配置上删除转发，不读写磁盘。
pub fn remove_tunnel_in_config(config: &mut Config, name: &str) -> Result<(), CoreError> {
    let position = config
        .tunnels
        .iter()
        .position(|tunnel| tunnel.name == name)
        .ok_or_else(|| CoreError::NotFound(format!("tunnel '{name}' was not found")))?;
    config.tunnels.remove(position);
    Ok(())
}

pub fn remove_tunnel(path: &Path, name: &str) -> Result<(), CoreError> {
    mutate_locked_config(path, |config| remove_tunnel_in_config(config, name))
}

/// 按名称启动一个转发。
pub fn start_tunnel(
    config: &Config,
    name: &str,
    options: StartOptions<'_>,
) -> Result<OpenSshForward, CoreError> {
    start_with(config, name, options, OpenSshForward::start)
}

/// Desktop forwards opt in to counting the existing jump proxy's SSH stream.
pub fn start_monitored_tunnel(
    config: &Config,
    name: &str,
    options: StartOptions<'_>,
) -> Result<OpenSshForward, CoreError> {
    start_with(config, name, options, OpenSshForward::start_monitored)
}

fn start_with(
    config: &Config,
    name: &str,
    options: StartOptions<'_>,
    start: fn(&ForwardSpec<'_>) -> Result<OpenSshForward, SshError>,
) -> Result<OpenSshForward, CoreError> {
    let tunnel = config
        .tunnels
        .iter()
        .find(|tunnel| tunnel.name == name)
        .ok_or_else(|| CoreError::NotFound(format!("tunnel '{name}' was not found")))?;
    if !tunnel.enabled {
        return Err(CoreError::Disabled(format!("tunnel '{name}' is disabled")));
    }
    let host = config
        .hosts
        .iter()
        .find(|host| host.id == tunnel.host_id)
        .ok_or_else(|| CoreError::NotFound(format!("host for tunnel '{name}' was not found")))?;
    if !host.enabled {
        return Err(CoreError::Disabled(format!(
            "host '{}' is disabled",
            host.name
        )));
    }
    let jump_host = resolve_jump_host(config, host)?;

    Ok(start(&ForwardSpec {
        settings: &config.settings,
        host,
        tunnel,
        jump_host,
        known_hosts: options.known_hosts,
        log_path: options.log_path,
    })?)
}

pub fn resolve_jump_host<'a>(
    config: &'a Config,
    host: &Host,
) -> Result<Option<&'a Host>, CoreError> {
    let Some(id) = host.jump_host_id.as_deref() else {
        return Ok(None);
    };
    if id == host.id || host.proxy_command.is_some() {
        return Err(CoreError::Conflict(format!(
            "invalid jump configuration for '{}'",
            host.name
        )));
    }
    let jump = config
        .hosts
        .iter()
        .find(|jump| jump.id == id)
        .ok_or_else(|| {
            CoreError::NotFound(format!("jump host for '{}' was not found", host.name))
        })?;
    if !jump.enabled || jump.jump_host_id.is_some() {
        return Err(CoreError::Conflict(format!(
            "jump host '{}' must be enabled and use a single SSH hop",
            jump.name
        )));
    }
    Ok(Some(jump))
}

#[cfg(test)]
mod tests;
