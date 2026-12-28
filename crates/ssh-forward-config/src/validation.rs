use std::{collections::HashSet, io, net::IpAddr, path::PathBuf};

use thiserror::Error;
use uuid::Uuid;

use crate::{AuthType, CONFIG_VERSION, Config, TunnelType};

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read configuration {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("cannot parse configuration {path}: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("cannot create configuration directory {path}: {source}")]
    CreateDirectory { path: PathBuf, source: io::Error },
    #[error("cannot lock configuration {path}: {source}")]
    Lock { path: PathBuf, source: io::Error },
    #[error("cannot write configuration {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
    #[error(
        "提交时发生冲突或无法核对原件。目标文件可能已更新，请先核对 {path} 和保留的恢复文件 {recovery}，请勿直接重试。{reason}"
    )]
    Recovery {
        path: PathBuf,
        recovery: PathBuf,
        reason: String,
    },
    #[error("cannot replace configuration {temporary_path} with {path}: {source}")]
    Replace {
        temporary_path: PathBuf,
        path: PathBuf,
        source: io::Error,
    },
    #[error(
        "configuration version {found} is newer than the supported version {supported}; please upgrade SSH Forward"
    )]
    UnsupportedVersion { found: u32, supported: u32 },
    #[error("configuration validation failed: {0}")]
    Validation(String),
}

pub fn validate(config: &Config) -> Result<(), ConfigError> {
    if config.version != CONFIG_VERSION {
        return Err(ConfigError::Validation(format!(
            "unsupported configuration version {}; expected {CONFIG_VERSION}",
            config.version
        )));
    }
    if config.settings.connect_timeout_seconds == 0 {
        return Err(ConfigError::Validation(
            "connect_timeout_seconds must be at least 1".into(),
        ));
    }

    let mut ids = HashSet::new();
    let mut host_ids = HashSet::new();
    let mut host_names = HashSet::new();
    for host in &config.hosts {
        require_id(&mut ids, &host.id, "host")?;
        host_ids.insert(host.id.as_str());
        require_nonempty(&host.name, "host name")?;
        require_unique_name(&mut host_names, &host.name, "host")?;
        require_ssh_token(&host.hostname, "host hostname")?;
        require_ssh_token(&host.username, "host username")?;
        require_port(host.port, "host port")?;
        validate_custom_options_for(&host.custom_options, &host.name)?;
        if let Some(jump_id) = &host.jump_host_id
            && jump_id == &host.id
        {
            return Err(ConfigError::Validation(format!(
                "host '{}' cannot reference itself as jump_host_id",
                host.name
            )));
        }
        if host.jump_host_id.is_some() && host.proxy_command.is_some() {
            return Err(ConfigError::Validation(format!(
                "host '{}' cannot use both jump_host_id and proxy_command",
                host.name
            )));
        }
        if host.auth.kind == AuthType::PrivateKey {
            match &host.auth.private_key {
                Some(path) if !path.trim().is_empty() => {}
                _ => {
                    return Err(ConfigError::Validation(format!(
                        "host '{}' uses private_key authentication but has no private_key path",
                        host.name
                    )));
                }
            }
        }
        if host.auth.kind == AuthType::Password {
            let has_encrypted_password = host
                .auth
                .encrypted_password
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty());
            let has_legacy_credential = host
                .auth
                .credential_id
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty());
            if !has_encrypted_password && !has_legacy_credential {
                return Err(ConfigError::Validation(format!(
                    "host '{}' uses password authentication but has no encrypted_password",
                    host.name
                )));
            }
        }
    }
    for host in &config.hosts {
        if let Some(jump_id) = &host.jump_host_id {
            let jump = config
                .hosts
                .iter()
                .find(|candidate| candidate.id == *jump_id)
                .ok_or_else(|| {
                    ConfigError::Validation(format!(
                        "host '{}' references unknown jump_host_id '{jump_id}'",
                        host.name
                    ))
                })?;
            if !jump.enabled {
                return Err(ConfigError::Validation(format!(
                    "host '{}' references disabled jump host '{}'",
                    host.name, jump.name
                )));
            }
            if jump.jump_host_id.is_some() {
                return Err(ConfigError::Validation(format!(
                    "host '{}' uses multi-level jump hosts, which are not supported",
                    host.name
                )));
            }
        }
        validate_jump_chain(config, host)?;
    }
    let mut tunnel_names = HashSet::new();
    for tunnel in &config.tunnels {
        require_id(&mut ids, &tunnel.id, "tunnel")?;
        require_nonempty(&tunnel.name, "tunnel name")?;
        require_unique_name(&mut tunnel_names, &tunnel.name, "tunnel")?;
        validate_custom_options_for(&tunnel.custom_options, &tunnel.name)?;
        if let Some(browser_path) = tunnel
            .browser_path
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            crate::parse_browser_access(browser_path).map_err(|message| {
                ConfigError::Validation(format!(
                    "tunnel '{}' has invalid browser_path: {message}",
                    tunnel.name
                ))
            })?;
        }
        if !host_ids.contains(tunnel.host_id.as_str()) {
            return Err(ConfigError::Validation(format!(
                "tunnel '{}' references unknown host_id '{}'",
                tunnel.name, tunnel.host_id
            )));
        }
        require_nonempty(&tunnel.local.host, "local host")?;
        require_port(tunnel.local.port, "local port")?;

        match tunnel.kind {
            TunnelType::Local | TunnelType::Remote => {
                let remote = tunnel.remote.as_ref().ok_or_else(|| {
                    ConfigError::Validation(format!(
                        "tunnel '{}' is {:?} but missing remote endpoint",
                        tunnel.name, tunnel.kind
                    ))
                })?;
                require_nonempty(&remote.host, "remote host")?;
                require_port(remote.port, "remote port")?;
            }
            TunnelType::Dynamic => {
                if tunnel.remote.is_some() {
                    return Err(ConfigError::Validation(format!(
                        "dynamic tunnel '{}' must not define a remote endpoint",
                        tunnel.name
                    )));
                }
            }
        }

        if tunnel.kind != TunnelType::Remote && !is_supported_bind_address(&tunnel.local.host) {
            return Err(ConfigError::Validation(format!(
                "tunnel '{}' binds to unsupported address '{}'",
                tunnel.name, tunnel.local.host
            )));
        }
    }
    let active: Vec<_> = config
        .tunnels
        .iter()
        .filter(|tunnel| tunnel.enabled && tunnel.kind != TunnelType::Remote)
        .collect();
    for (index, left) in active.iter().enumerate() {
        for right in &active[index + 1..] {
            if left.local.port == right.local.port
                && listen_addresses_conflict(&left.local.host, &right.local.host)
            {
                return Err(ConfigError::Validation(format!(
                    "tunnel '{}' and tunnel '{}' conflict on local port {}",
                    left.name, right.name, left.local.port
                )));
            }
        }
    }
    Ok(())
}

/// 校验自定义选项列表，拒绝包含控制字符或由 SSH Forward 托管的 OpenSSH 选项。
pub fn validate_custom_options(options: &[String]) -> Result<(), ConfigError> {
    validate_custom_options_for(options, "configuration")
}

fn validate_custom_options_for(options: &[String], owner: &str) -> Result<(), ConfigError> {
    const MANAGED: [&str; 20] = [
        "localforward",
        "dynamicforward",
        "remoteforward",
        "exitonforwardfailure",
        "userknownhostsfile",
        "stricthostkeychecking",
        "proxyjump",
        "proxycommand",
        "hostname",
        "hostkeyalias",
        "user",
        "port",
        "localcommand",
        "permitlocalcommand",
        "remotecommand",
        "knownhostscommand",
        "pkcs11provider",
        "securitykeyprovider",
        "match",
        "include",
    ];
    for option in options {
        if option.chars().any(char::is_control) {
            return Err(ConfigError::Validation(format!(
                "'{owner}' custom option contains control characters"
            )));
        }
        let name = option
            .trim()
            .split(|ch: char| ch == '=' || ch.is_whitespace())
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if MANAGED.contains(&name.as_str()) {
            return Err(ConfigError::Validation(format!(
                "'{owner}' custom option '{name}' is managed by SSH Forward"
            )));
        }
    }
    Ok(())
}

fn require_id(ids: &mut HashSet<String>, id: &str, kind: &str) -> Result<(), ConfigError> {
    require_nonempty(id, &format!("{kind} id"))?;
    Uuid::parse_str(id)
        .map_err(|_| ConfigError::Validation(format!("{kind} id '{id}' must be a valid UUID")))?;
    if !ids.insert(id.into()) {
        return Err(ConfigError::Validation(format!(
            "duplicate {kind} id '{id}'"
        )));
    }
    Ok(())
}

fn require_unique_name(
    names: &mut HashSet<String>,
    name: &str,
    kind: &str,
) -> Result<(), ConfigError> {
    if names.insert(name.to_owned()) {
        Ok(())
    } else {
        Err(ConfigError::Validation(format!(
            "duplicate {kind} name '{name}'"
        )))
    }
}

fn validate_jump_chain(config: &Config, origin: &crate::Host) -> Result<(), ConfigError> {
    let mut visited = HashSet::from([origin.id.as_str()]);
    let mut current = origin;
    while let Some(jump_id) = current.jump_host_id.as_deref() {
        if !visited.insert(jump_id) {
            return Err(ConfigError::Validation(format!(
                "jump host cycle detected from host '{}'",
                origin.name
            )));
        }
        current = config
            .hosts
            .iter()
            .find(|host| host.id == jump_id)
            .ok_or_else(|| {
                ConfigError::Validation(format!(
                    "host '{}' references unknown jump_host_id '{jump_id}'",
                    current.name
                ))
            })?;
    }
    Ok(())
}

fn is_supported_bind_address(host: &str) -> bool {
    let normalized = normalize_bind_address(host);
    normalized == "localhost" || normalized.parse::<IpAddr>().is_ok()
}

pub fn listen_addresses_conflict(left: &str, right: &str) -> bool {
    let left = normalize_bind_address(left);
    let right = normalize_bind_address(right);
    if left == right {
        return true;
    }
    let ip = |host: &str| host.parse::<IpAddr>().ok();
    let (left_ip, right_ip) = (ip(&left), ip(&right));
    let loopback = |host: &str, addr: Option<IpAddr>| {
        host == "localhost" || addr.is_some_and(|value| value.is_loopback())
    };
    if loopback(&left, left_ip) && loopback(&right, right_ip) {
        return true;
    }
    let is_v4 = |host: &str, addr: Option<IpAddr>| {
        host == "localhost" || matches!(addr, Some(IpAddr::V4(_)))
    };
    let is_v6 = |host: &str, addr: Option<IpAddr>| {
        host == "localhost" || matches!(addr, Some(IpAddr::V6(_)))
    };
    let wildcard_v4 =
        |addr: Option<IpAddr>| matches!(addr, Some(IpAddr::V4(value)) if value.is_unspecified());
    let wildcard_v6 =
        |addr: Option<IpAddr>| matches!(addr, Some(IpAddr::V6(value)) if value.is_unspecified());
    wildcard_v4(left_ip) && is_v4(&right, right_ip)
        || wildcard_v4(right_ip) && is_v4(&left, left_ip)
        || wildcard_v6(left_ip) && is_v6(&right, right_ip)
        || wildcard_v6(right_ip) && is_v6(&left, left_ip)
}

fn normalize_bind_address(host: &str) -> String {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host)
        .to_ascii_lowercase();
    host.parse::<IpAddr>()
        .map(|ip| ip.to_string())
        .unwrap_or(host)
}

fn require_nonempty(value: &str, field: &str) -> Result<(), ConfigError> {
    if value.trim().is_empty() {
        Err(ConfigError::Validation(format!("{field} cannot be empty")))
    } else {
        Ok(())
    }
}

fn require_ssh_token(value: &str, field: &str) -> Result<(), ConfigError> {
    require_nonempty(value, field)?;
    let trimmed = value.trim();
    if trimmed.starts_with('-') {
        return Err(ConfigError::Validation(format!(
            "{field} cannot start with '-'"
        )));
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(ConfigError::Validation(format!(
            "{field} cannot contain whitespace or control characters"
        )));
    }
    Ok(())
}

fn require_port(port: u16, field: &str) -> Result<(), ConfigError> {
    if port == 0 {
        Err(ConfigError::Validation(format!(
            "{field} must be in range 1..=65535"
        )))
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "validation_tests.rs"]
mod tests;
