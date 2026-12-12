use std::{collections::HashSet, io, path::PathBuf};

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
        validate_custom_options(&host.custom_options, &host.name)?;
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
        validate_custom_options(&tunnel.custom_options, &tunnel.name)?;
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
    Ok(())
}

fn validate_custom_options(options: &[String], owner: &str) -> Result<(), ConfigError> {
    const MANAGED: [&str; 11] = [
        "localforward",
        "dynamicforward",
        "remoteforward",
        "exitonforwardfailure",
        "userknownhostsfile",
        "stricthostkeychecking",
        "proxyjump",
        "proxycommand",
        "localcommand",
        "permitlocalcommand",
        "remotecommand",
    ];
    for option in options {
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
    matches!(
        normalize_bind_address(host).as_str(),
        "127.0.0.1" | "::1" | "localhost" | "0.0.0.0" | "::"
    )
}

pub fn listen_addresses_conflict(left: &str, right: &str) -> bool {
    let left = normalize_bind_address(left);
    let right = normalize_bind_address(right);
    if left == right {
        return true;
    }
    let loopback = |host: &str| matches!(host, "localhost" | "127.0.0.1" | "::1");
    loopback(&left) && loopback(&right)
        || left == "0.0.0.0" && matches!(right.as_str(), "localhost" | "127.0.0.1")
        || right == "0.0.0.0" && matches!(left.as_str(), "localhost" | "127.0.0.1")
        || left == "::" && matches!(right.as_str(), "localhost" | "::1")
        || right == "::" && matches!(left.as_str(), "localhost" | "::1")
}

fn normalize_bind_address(host: &str) -> String {
    let host = host.trim();
    host.strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host)
        .to_ascii_lowercase()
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
mod tests {
    use super::*;
    use crate::{Auth, Endpoint, Host, Settings, Tunnel};

    fn host(id: &str, name: &str) -> Host {
        Host {
            id: id.into(),
            name: name.into(),
            hostname: "example.test".into(),
            port: 22,
            username: "alice".into(),
            auth: Auth::default(),
            jump_host_id: None,
            proxy_command: None,
            identities_only: None,
            certificate_file: None,
            compression: None,
            custom_options: Vec::new(),
            enabled: true,
        }
    }

    fn config(hosts: Vec<Host>, tunnels: Vec<Tunnel>) -> Config {
        Config {
            version: CONFIG_VERSION,
            settings: Settings::default(),
            hosts,
            tunnels,
        }
    }

    #[test]
    fn rejects_duplicate_names_and_non_uuid_ids() {
        let first = host("11111111-1111-1111-1111-111111111111", "same");
        let second = host("22222222-2222-2222-2222-222222222222", "same");
        assert!(validate(&config(vec![first.clone(), second], vec![])).is_err());
        assert!(
            validate(&config(
                vec![Host {
                    id: "invalid".into(),
                    ..first
                }],
                vec![]
            ))
            .is_err()
        );
        let target = host("33333333-3333-3333-3333-333333333333", "target");
        let tunnel = Tunnel {
            id: "44444444-4444-4444-4444-444444444444".into(),
            name: "same".into(),
            host_id: target.id.clone(),
            kind: TunnelType::Dynamic,
            local: Endpoint::localhost(1080),
            remote: None,
            gateway_ports: false,
            custom_options: Vec::new(),
            auto_start: false,
            auto_reconnect: true,
            auto_open_browser: false,
            browser_path: None,
            enabled: true,
        };
        let duplicate = Tunnel {
            id: "55555555-5555-5555-5555-555555555555".into(),
            ..tunnel.clone()
        };
        assert!(validate(&config(vec![target], vec![tunnel, duplicate])).is_err());
    }

    #[test]
    fn remote_targets_may_use_lan_addresses_but_dynamic_remote_is_rejected() {
        let host = host("11111111-1111-1111-1111-111111111111", "target");
        let mut tunnel = Tunnel {
            id: "22222222-2222-2222-2222-222222222222".into(),
            name: "remote".into(),
            host_id: host.id.clone(),
            kind: TunnelType::Remote,
            local: Endpoint {
                host: "192.168.1.20".into(),
                port: 80,
            },
            remote: Some(Endpoint::localhost(8080)),
            gateway_ports: false,
            custom_options: Vec::new(),
            auto_start: false,
            auto_reconnect: true,
            auto_open_browser: false,
            browser_path: None,
            enabled: true,
        };
        validate(&config(vec![host.clone()], vec![tunnel.clone()])).unwrap();
        tunnel.kind = TunnelType::Dynamic;
        assert!(validate(&config(vec![host], vec![tunnel])).is_err());
    }

    #[test]
    fn rejects_jump_cycles_disabled_jumps_and_proxy_conflicts() {
        let mut first = host("11111111-1111-1111-1111-111111111111", "first");
        let mut second = host("22222222-2222-2222-2222-222222222222", "second");
        first.jump_host_id = Some(second.id.clone());
        second.jump_host_id = Some(first.id.clone());
        assert!(validate(&config(vec![first.clone(), second.clone()], vec![])).is_err());
        second.jump_host_id = None;
        second.enabled = false;
        assert!(validate(&config(vec![first.clone(), second.clone()], vec![])).is_err());
        second.enabled = true;
        first.proxy_command = Some("ssh proxy".into());
        assert!(validate(&config(vec![first, second], vec![])).is_err());
    }

    #[test]
    fn rejects_multi_level_jumps_and_managed_custom_options() {
        let mut first = host("11111111-1111-1111-1111-111111111111", "first");
        let mut second = host("22222222-2222-2222-2222-222222222222", "second");
        let third = host("33333333-3333-3333-3333-333333333333", "third");
        first.jump_host_id = Some(second.id.clone());
        second.jump_host_id = Some(third.id.clone());
        assert!(validate(&config(vec![first, second, third], vec![])).is_err());
        let mut owner = host("44444444-4444-4444-4444-444444444444", "owner");
        owner.custom_options = vec!["LocalForward=127.0.0.1:1 example:1".into()];
        assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
        owner.custom_options = vec!["ProxyCommand\tcalc.exe".into()];
        assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
        owner.custom_options = vec!["LocalCommand=whoami".into()];
        assert!(validate(&config(vec![owner], vec![])).is_err());
    }

    #[test]
    fn detects_equivalent_listen_addresses_conservatively() {
        assert!(listen_addresses_conflict("localhost", "127.0.0.1"));
        assert!(listen_addresses_conflict("LOCALHOST", "::1"));
        assert!(listen_addresses_conflict("[::1]", "::1"));
        assert!(listen_addresses_conflict("::", "[::1]"));
        assert!(listen_addresses_conflict("0.0.0.0", "127.0.0.1"));
        assert!(!listen_addresses_conflict("0.0.0.0", "::1"));
        assert!(!listen_addresses_conflict("::", "127.0.0.1"));
        assert!(!listen_addresses_conflict("127.0.0.1", "192.168.1.20"));
    }

    #[test]
    fn rejects_option_like_or_whitespace_host_tokens() {
        let mut bad_host = host("11111111-1111-1111-1111-111111111111", "bad");
        bad_host.hostname = "-oProxyCommand=calc".into();
        assert!(validate(&config(vec![bad_host.clone()], vec![])).is_err());
        bad_host.hostname = "example.test".into();
        bad_host.username = "-alice".into();
        assert!(validate(&config(vec![bad_host.clone()], vec![])).is_err());
        bad_host.username = "alice bob".into();
        assert!(validate(&config(vec![bad_host], vec![])).is_err());
    }
}
