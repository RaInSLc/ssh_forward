use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use ssh_forward_config::{Auth, AuthType, Host, load};
use ssh_forward_core::{AuthInput, HostDraft};
use tauri::State;

use crate::{
    inputs::{HostInput, host_draft},
    key_provisioning_process::{prepare_connection, run_ssh},
    runtime::AppState,
};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SshConfigHostCandidate {
    pub(crate) name: String,
    pub(crate) hostname: String,
    pub(crate) port: u16,
    pub(crate) username: String,
    pub(crate) private_key: Option<String>,
}

#[tauri::command]
pub(crate) async fn test_host_connection(
    input: HostInput,
    original_name: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        test_host_connection_sync(&state, input, original_name.as_deref())
    })
    .await
    .map_err(|error| format!("连接测试后台任务失败：{error}"))?
}

fn clean(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn same_connection_identity(existing: &Host, draft: &HostDraft) -> bool {
    existing.hostname == draft.hostname.trim()
        && existing.port == draft.port
        && existing.username == draft.username.trim()
        && existing.jump_host_id.as_deref() == clean(draft.jump_host_id.as_deref())
        && existing.proxy_command.as_deref() == clean(draft.proxy_command.as_deref())
}

fn validate_custom_options(options: &[String]) -> Result<(), String> {
    const MANAGED: [&str; 16] = [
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
        "knownhostscommand",
        "pkcs11provider",
        "securitykeyprovider",
        "match",
        "include",
    ];
    for option in options {
        if option.chars().any(char::is_control) {
            return Err("自定义选项不能包含控制字符".into());
        }
        let name = option
            .trim()
            .split(|ch: char| ch == '=' || ch.is_whitespace())
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if MANAGED.contains(&name.as_str()) {
            return Err(format!(
                "自定义选项 '{name}' 由 SSH Forward 托管，不能用于测试连接"
            ));
        }
    }
    Ok(())
}

fn test_host_connection_sync(
    state: &AppState,
    input: HostInput,
    original_name: Option<&str>,
) -> Result<String, String> {
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = load(&path).map_err(|error| error.to_string())?;
    let draft = host_draft(input)?;
    validate_custom_options(&draft.custom_options)?;
    let existing =
        original_name.and_then(|name| config.hosts.iter().find(|item| item.name == name));

    let (auth_kind, private_key, credential) = match &draft.auth {
        AuthInput::SshAgent => (AuthType::SshAgent, None, None),
        AuthInput::PrivateKey { path } => (AuthType::PrivateKey, Some(path.clone()), None),
        AuthInput::Password { encrypted_password } => {
            let encrypted = encrypted_password
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    existing
                        .filter(|host| {
                            host.auth.kind == AuthType::Password
                                && same_connection_identity(host, &draft)
                        })
                        .and_then(|host| host.auth.encrypted_password.as_deref())
                        .filter(|value| !value.trim().is_empty())
                        .map(str::to_owned)
                })
                .ok_or("请输入密码后再测试连接")?;
            (AuthType::Password, None, Some(encrypted))
        }
    };

    let candidate = Host {
        id: existing
            .map(|item| item.id.clone())
            .unwrap_or_else(|| "test-host".into()),
        name: draft.name.trim().to_owned(),
        hostname: draft.hostname.trim().to_owned(),
        port: draft.port,
        username: draft.username.trim().to_owned(),
        auth: Auth {
            kind: auth_kind,
            private_key,
            credential_id: None,
            encrypted_password: credential,
        },
        jump_host_id: draft.jump_host_id,
        proxy_command: draft.proxy_command,
        identities_only: draft.identities_only,
        certificate_file: draft.certificate_file,
        compression: draft.compression,
        custom_options: draft.custom_options,
        enabled: true,
    };

    if candidate.hostname.is_empty()
        || candidate.hostname.starts_with('-')
        || candidate.username.is_empty()
        || candidate.username.starts_with('-')
    {
        return Err("主机地址或用户名格式无效".into());
    }

    let known_hosts = ssh_forward_core::known_hosts_path(&path);
    let command = prepare_connection(&config, &candidate, Some(&known_hosts), None)?;
    let output = run_ssh(command, "true", None)?;
    if output.status.success() {
        Ok(format!(
            "连接测试通过：{}@{}:{}",
            candidate.username, candidate.hostname, candidate.port
        ))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            "SSH 返回非零退出码".into()
        } else {
            stderr
        };
        Err(format!("连接测试失败：{detail}"))
    }
}

#[tauri::command]
pub(crate) fn import_ssh_config_hosts() -> Result<Vec<SshConfigHostCandidate>, String> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or("无法定位当前用户主目录")?;
    let path = home.join(".ssh").join("config");
    if !path.is_file() {
        return Err(format!("未找到本机 SSH 配置文件：{}", path.display()));
    }
    let content =
        fs::read_to_string(&path).map_err(|error| format!("无法读取 ~/.ssh/config：{error}"))?;
    Ok(parse_ssh_config(&content, &home))
}

#[tauri::command]
pub(crate) fn export_sanitized_config(state: State<'_, AppState>) -> Result<String, String> {
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = load(&path).map_err(|error| error.to_string())?;
    let sanitized = ssh_forward_config::sanitize_for_sharing(&config);
    serde_json::to_string_pretty(&sanitized).map_err(|error| format!("无法序列化导出配置：{error}"))
}

pub(crate) fn parse_ssh_config(content: &str, home: &Path) -> Vec<SshConfigHostCandidate> {
    let default_user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .filter(|value| !value.trim().is_empty() && !value.trim().starts_with('-'))
        .unwrap_or_else(|| "root".into());
    let mut global_user: Option<String> = None;
    let mut global_port: u16 = 22;
    let mut global_identity: Option<String> = None;
    let mut in_wildcard = false;

    let mut hosts = Vec::new();
    let mut current_aliases: Vec<String> = Vec::new();
    let mut hostname: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut username: Option<String> = None;
    let mut identity: Option<String> = None;

    fn unquote(raw: &str) -> &str {
        raw.trim().trim_matches('"').trim_matches('\'').trim()
    }

    let flush = |aliases: &mut Vec<String>,
                 hostname: &mut Option<String>,
                 port: &mut Option<u16>,
                 username: &mut Option<String>,
                 identity: &mut Option<String>,
                 global_user: &Option<String>,
                 global_port: u16,
                 global_identity: &Option<String>,
                 out: &mut Vec<SshConfigHostCandidate>| {
        for alias in aliases.drain(..) {
            if alias.contains('*') || alias.contains('?') || alias.starts_with('!') {
                continue;
            }
            let target_host = hostname.clone().unwrap_or_else(|| alias.clone());
            if target_host.starts_with('-') || target_host.is_empty() {
                continue;
            }
            let target_user = username
                .clone()
                .or_else(|| global_user.clone())
                .unwrap_or_else(|| default_user.clone());
            if target_user.starts_with('-') || target_user.is_empty() {
                continue;
            }
            out.push(SshConfigHostCandidate {
                name: alias,
                hostname: target_host,
                port: port.unwrap_or(global_port),
                username: target_user,
                private_key: identity.clone().or_else(|| global_identity.clone()),
            });
        }
        *hostname = None;
        *port = None;
        *username = None;
        *identity = None;
    };

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, |ch: char| ch.is_whitespace() || ch == '=');
        let key = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let value = unquote(parts.next().unwrap_or("").trim().trim_start_matches('='));
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            "host" => {
                flush(
                    &mut current_aliases,
                    &mut hostname,
                    &mut port,
                    &mut username,
                    &mut identity,
                    &global_user,
                    global_port,
                    &global_identity,
                    &mut hosts,
                );
                let aliases: Vec<String> = value
                    .split_whitespace()
                    .map(|item| unquote(item).to_owned())
                    .collect();
                in_wildcard = aliases.iter().any(|item| item == "*");
                current_aliases = aliases;
            }
            "hostname" if !in_wildcard => hostname = Some(value.to_owned()),
            "port" => {
                if let Ok(parsed) = value.parse::<u16>()
                    && parsed > 0
                {
                    if in_wildcard {
                        global_port = parsed;
                    } else {
                        port = Some(parsed);
                    }
                }
            }
            "user" => {
                if in_wildcard {
                    global_user = Some(value.to_owned());
                } else {
                    username = Some(value.to_owned());
                }
            }
            "identityfile" => {
                let expanded = if let Some(rest) = value.strip_prefix("~/") {
                    home.join(rest).display().to_string()
                } else {
                    value.to_owned()
                };
                if in_wildcard {
                    global_identity = Some(expanded);
                } else {
                    identity = Some(expanded);
                }
            }
            _ => {}
        }
    }
    flush(
        &mut current_aliases,
        &mut hostname,
        &mut port,
        &mut username,
        &mut identity,
        &global_user,
        global_port,
        &global_identity,
        &mut hosts,
    );
    hosts
}

#[cfg(test)]
mod tests {
    use super::parse_ssh_config;
    use std::path::Path;

    #[test]
    fn parses_standard_ssh_config_and_skips_wildcards() {
        let sample = r#"
# global default
Host *
    ServerAliveInterval 60

Host prod-web
    HostName 10.0.0.10
    User deploy
    Port 2222
    IdentityFile ~/.ssh/id_ed25519

Host db-box
    HostName db.internal
    User postgres
"#;
        let parsed = parse_ssh_config(sample, Path::new("/home/tester"));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "prod-web");
        assert_eq!(parsed[0].hostname, "10.0.0.10");
        assert_eq!(parsed[0].username, "deploy");
        assert_eq!(parsed[0].port, 2222);
        assert!(
            parsed[0]
                .private_key
                .as_deref()
                .is_some_and(|p| p.ends_with("id_ed25519"))
        );
        assert_eq!(parsed[1].name, "db-box");
        assert_eq!(parsed[1].port, 22);
    }
}

#[cfg(test)]
mod export_tests {
    use ssh_forward_config::sanitize_for_sharing;
    use ssh_forward_config::{AuthType, Config};

    #[test]
    fn export_clears_credentials_and_paths_but_keeps_jump_relationships() {
        let mut config: Config = serde_json::from_value(serde_json::json!({
            "version": 2,
            "hosts": [
                {
                    "id": "57849f68-391f-4a8c-865f-b956b870544d", "name": "jump",
                    "hostname": "jump.example", "username": "jump",
                    "auth": {"type": "private_key", "private_key": "private-key-file"},
                    "certificate_file": "certificate-file",
                    "custom_options": ["IdentityFile=another-identity"]
                },
                {
                    "id": "1c581b9e-8eb7-4c25-9891-b59feb459944", "name": "target",
                    "hostname": "target.example", "username": "target",
                    "jump_host_id": "57849f68-391f-4a8c-865f-b956b870544d",
                    "auth": {"type": "password", "encrypted_password": "ciphertext"}
                }
            ],
            "tunnels": [{
                "id": "eff19849-23eb-4315-82e7-b61be3fe465d", "name": "service",
                "host_id": "1c581b9e-8eb7-4c25-9891-b59feb459944", "type": "local",
                "local": {"host": "127.0.0.1", "port": 18080},
                "remote": {"host": "127.0.0.1", "port": 8080},
                "auto_open_browser": true, "browser_path": "/example-access-code",
                "custom_options": ["IdentityFile=extra-entry"]
            }]
        }))
        .unwrap();
        config.hosts[0].proxy_command = Some("example-proxy".into());

        let config = sanitize_for_sharing(&config);

        assert_eq!(
            config.hosts[1].jump_host_id.as_deref(),
            Some(config.hosts[0].id.as_str())
        );
        assert_eq!(config.tunnels[0].host_id, config.hosts[1].id);
        for host in &config.hosts {
            assert_eq!(host.auth.kind, AuthType::SshAgent);
            assert!(host.auth.private_key.is_none());
            assert!(host.auth.encrypted_password.is_none());
            assert!(host.auth.credential_id.is_none());
            assert!(host.certificate_file.is_none());
            assert!(host.proxy_command.is_none());
            assert!(host.custom_options.is_empty());
        }
        let tunnel = &config.tunnels[0];
        assert!(tunnel.browser_path.is_none());
        assert!(tunnel.custom_options.is_empty());
        ssh_forward_config::validate(&config).unwrap();
    }
}
