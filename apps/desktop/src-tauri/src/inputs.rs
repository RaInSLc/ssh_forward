use serde::Deserialize;
use ssh_forward_config::{AuthType, Endpoint, HostKeyPolicy, TunnelType};
use ssh_forward_core::{AuthInput, HostDraft, TunnelDraft};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostInput {
    name: String,
    hostname: String,
    port: u16,
    username: String,
    auth_type: AuthType,
    private_key: Option<String>,
    password: Option<String>,
    jump_host_id: Option<String>,
    proxy_command: Option<String>,
    identities_only: Option<bool>,
    certificate_file: Option<String>,
    compression: Option<bool>,
    custom_options: Option<Vec<String>>,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelInput {
    name: String,
    host_name: String,
    #[serde(default = "default_tunnel_type")]
    kind: TunnelType,
    local_host: String,
    local_port: u16,
    remote_host: Option<String>,
    remote_port: Option<u16>,
    gateway_ports: Option<bool>,
    custom_options: Option<Vec<String>>,
    auto_start: bool,
    auto_reconnect: bool,
    auto_open_browser: bool,
    browser_path: Option<String>,
    enabled: bool,
}

fn default_tunnel_type() -> TunnelType {
    TunnelType::Local
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsInput {
    host_key_policy: Option<HostKeyPolicy>,
    connect_timeout_seconds: Option<u16>,
    server_alive_interval_seconds: Option<u16>,
    server_alive_count_max: Option<u16>,
    tcp_keep_alive: Option<bool>,
    compression: Option<bool>,
}

impl SettingsInput {
    pub(crate) fn apply_to(self, settings: &mut ssh_forward_config::Settings) {
        if let Some(value) = self.host_key_policy {
            settings.host_key_policy = value;
        }
        if let Some(value) = self.connect_timeout_seconds {
            settings.connect_timeout_seconds = value;
        }
        if let Some(value) = self.server_alive_interval_seconds {
            settings.server_alive_interval_seconds = value;
        }
        if let Some(value) = self.server_alive_count_max {
            settings.server_alive_count_max = value;
        }
        if let Some(value) = self.tcp_keep_alive {
            settings.tcp_keep_alive = value;
        }
        if let Some(value) = self.compression {
            settings.compression = value;
        }
    }
}

#[cfg(test)]
#[test]
fn timeout_patch_never_replaces_an_unedited_trust_policy() {
    let mut settings = ssh_forward_config::Settings {
        host_key_policy: HostKeyPolicy::Strict,
        ..Default::default()
    };
    let input: SettingsInput = serde_json::from_str(r#"{"connectTimeoutSeconds":13}"#).unwrap();
    input.apply_to(&mut settings);
    assert_eq!(settings.connect_timeout_seconds, 13);
    assert_eq!(settings.host_key_policy, HostKeyPolicy::Strict);
}

pub(crate) fn host_draft(input: HostInput) -> Result<HostDraft, String> {
    let auth = match input.auth_type {
        AuthType::SshAgent => AuthInput::SshAgent,
        AuthType::PrivateKey => {
            let path = input
                .private_key
                .filter(|value| !value.trim().is_empty())
                .ok_or("私钥认证需要提供私钥路径")?;
            AuthInput::PrivateKey { path }
        }
        AuthType::Password => {
            let encrypted_password = input
                .password
                .as_deref()
                .filter(|value| !value.is_empty())
                .map(crate::platform::protect_password)
                .transpose()?;
            AuthInput::Password { encrypted_password }
        }
    };

    Ok(HostDraft {
        name: input.name,
        hostname: input.hostname,
        port: input.port,
        username: input.username,
        auth,
        jump_host_id: input.jump_host_id,
        proxy_command: input.proxy_command,
        identities_only: input.identities_only,
        certificate_file: input.certificate_file,
        compression: input.compression,
        custom_options: input.custom_options.unwrap_or_default(),
        enabled: input.enabled,
    })
}

pub(crate) fn tunnel_draft(input: TunnelInput) -> Result<TunnelDraft, String> {
    let remote = match input.kind {
        TunnelType::Dynamic => None,
        TunnelType::Local | TunnelType::Remote => Some(Endpoint {
            host: input.remote_host.ok_or("远端目标主机不能为空")?,
            port: input.remote_port.ok_or("远端目标端口不能为空")?,
        }),
    };

    Ok(TunnelDraft {
        name: input.name,
        host_name: input.host_name,
        kind: input.kind,
        local: Endpoint {
            host: input.local_host,
            port: input.local_port,
        },
        remote,
        gateway_ports: input.gateway_ports.unwrap_or(false),
        custom_options: input.custom_options.unwrap_or_default(),
        auto_start: input.auto_start,
        auto_reconnect: input.auto_reconnect,
        auto_open_browser: input.auto_open_browser,
        browser_path: input.browser_path,
        enabled: input.enabled,
    })
}
