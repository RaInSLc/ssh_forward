use serde::{Deserialize, Serialize};

use crate::CONFIG_VERSION;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub hosts: Vec<Host>,
    #[serde(default)]
    pub tunnels: Vec<Tunnel>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            settings: Settings::default(),
            hosts: Vec::new(),
            tunnels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub host_key_policy: HostKeyPolicy,
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_seconds: u16,
    #[serde(default = "default_server_alive_interval")]
    pub server_alive_interval_seconds: u16,
    #[serde(default = "default_server_alive_count_max")]
    pub server_alive_count_max: u16,
    #[serde(default = "default_true")]
    pub tcp_keep_alive: bool,
    #[serde(default)]
    pub compression: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host_key_policy: HostKeyPolicy::default(),
            connect_timeout_seconds: default_connect_timeout(),
            server_alive_interval_seconds: default_server_alive_interval(),
            server_alive_count_max: default_server_alive_count_max(),
            tcp_keep_alive: true,
            compression: false,
        }
    }
}

/// Host Key 校验策略。
///
/// - `AcceptNew`（默认）：首次连接自动登记，之后密钥变更会被拒绝。
/// - `Strict`：必须已存在可信记录，未知主机直接拒绝（不自动登记）。
/// - `Insecure`：完全不做校验，密钥变更也不会被拒绝；需用户显式确认风险。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKeyPolicy {
    #[default]
    AcceptNew,
    Strict,
    Insecure,
}

impl HostKeyPolicy {
    /// 是否需要在连接前主动预登记 Host Key。
    pub fn should_prefetch(self) -> bool {
        matches!(self, Self::AcceptNew)
    }

    /// 传给 OpenSSH `StrictHostKeyChecking` 的取值。
    pub fn openssh_value(self) -> &'static str {
        match self {
            Self::AcceptNew => "accept-new",
            Self::Strict => "yes",
            Self::Insecure => "no",
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_connect_timeout() -> u16 {
    10
}
fn default_server_alive_interval() -> u16 {
    15
}
fn default_server_alive_count_max() -> u16 {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub hostname: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identities_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<bool>,
    #[serde(default)]
    pub custom_options: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Auth {
    #[serde(rename = "type", default)]
    pub kind: AuthType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_password: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    #[default]
    SshAgent,
    PrivateKey,
    Password,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: String,
    pub name: String,
    pub host_id: String,
    #[serde(rename = "type")]
    pub kind: TunnelType,
    pub local: Endpoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<Endpoint>,
    #[serde(default)]
    pub gateway_ports: bool,
    #[serde(default)]
    pub custom_options: Vec<String>,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,
    #[serde(default)]
    pub auto_open_browser: bool,
    /// 在浏览器中打开本地转发时追加的路径或安全码。
    ///
    /// 可填相对路径、查询串，或完整 `http(s)://` URL；主机与端口始终使用本地监听地址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_path: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TunnelType {
    Local,
    Dynamic,
    Remote,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub fn localhost(port: u16) -> Self {
        Self {
            host: "127.0.0.1".into(),
            port,
        }
    }
}
