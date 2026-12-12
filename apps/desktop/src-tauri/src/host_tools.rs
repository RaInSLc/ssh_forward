use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use ssh_forward_config::{Auth, AuthType, Host, load};
use ssh_forward_core::AuthInput;
use tauri::State;

use crate::{
    inputs::{HostInput, host_draft},
    key_provisioning_process::{connection_arguments, run_ssh},
    platform::{prefetch_host_key, unprotect_password},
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
    let existing = original_name
        .and_then(|name| config.hosts.iter().find(|item| item.name == name))
        .or_else(|| config.hosts.iter().find(|item| item.name == draft.name));

    let (auth_kind, private_key, password) = match draft.auth {
        AuthInput::SshAgent => (AuthType::SshAgent, None, None),
        AuthInput::PrivateKey { path } => (AuthType::PrivateKey, Some(path), None),
        AuthInput::Password { encrypted_password } => {
            let encrypted = encrypted_password
                .as_deref()
                .or_else(|| existing.and_then(|host| host.auth.encrypted_password.as_deref()))
                .ok_or("请输入密码后再测试连接")?;
            (
                AuthType::Password,
                None,
                Some(unprotect_password(encrypted)?),
            )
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
            encrypted_password: None,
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
    if config.settings.host_key_policy.should_prefetch() {
        prefetch_host_key(&candidate, &known_hosts)?;
    }

    let args = connection_arguments(
        &config,
        &candidate,
        Some(&known_hosts),
        password.is_some(),
        candidate.auth.private_key.as_deref().map(Path::new),
    )?;
    let output = run_ssh(args, Some("true"), None, password.as_deref())?;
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
    let mut config = load(&path).map_err(|error| error.to_string())?;
    for host in &mut config.hosts {
        if host.auth.kind == AuthType::Password {
            host.auth.kind = AuthType::SshAgent;
        }
        host.auth.encrypted_password = None;
        host.auth.credential_id = None;
    }
    serde_json::to_string_pretty(&config).map_err(|error| format!("无法序列化导出配置：{error}"))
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
