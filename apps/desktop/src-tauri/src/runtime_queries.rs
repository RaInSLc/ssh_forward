use std::{sync::atomic::Ordering, time::Instant};

use serde::Serialize;
use ssh_forward_config::{AuthType, Config, Host, HostKeyPolicy, Tunnel, TunnelType};

use super::{
    RuntimeEntry, RuntimePhase, RuntimeStore, StopSignal, TunnelStatus, retry_message,
    running_status, status,
};

pub(crate) type CancelInstanceResult<F> = (Option<u64>, Option<F>, Option<StopSignal>);

pub(crate) fn format_host_port(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

fn secret_fingerprint(secret: Option<&str>) -> Option<u64> {
    secret.map(|value| {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in value.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostHopSummary {
    pub(crate) id: String,
    pub(crate) hostname: String,
    pub(crate) port: u16,
    pub(crate) username: String,
    pub(crate) auth_kind: AuthType,
    pub(crate) private_key: Option<String>,
    pub(crate) password_fingerprint: Option<u64>,
    pub(crate) credential_fingerprint: Option<u64>,
    pub(crate) certificate_file: Option<String>,
    pub(crate) identities_only: Option<bool>,
    pub(crate) compression: Option<bool>,
    pub(crate) custom_options: Vec<String>,
    pub(crate) jump_host_id: Option<String>,
    pub(crate) proxy_command: Option<String>,
}

impl HostHopSummary {
    fn from_host(host: &Host) -> Self {
        Self {
            id: host.id.clone(),
            hostname: host.hostname.clone(),
            port: host.port,
            username: host.username.clone(),
            auth_kind: host.auth.kind.clone(),
            private_key: host.auth.private_key.clone(),
            password_fingerprint: secret_fingerprint(host.auth.encrypted_password.as_deref()),
            credential_fingerprint: secret_fingerprint(host.auth.credential_id.as_deref()),
            certificate_file: host.certificate_file.clone(),
            identities_only: host.identities_only,
            compression: host.compression,
            custom_options: host.custom_options.clone(),
            jump_host_id: host.jump_host_id.clone(),
            proxy_command: host.proxy_command.clone(),
        }
    }
}

/// 隧道启动时记录的完整非敏感逐跳路由摘要，用于配置漂移对比与外部删除后保持管理可见。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveTunnelMeta {
    pub(crate) name: String,
    pub(crate) host_id: String,
    pub(crate) kind: TunnelType,
    pub(crate) local_host: String,
    pub(crate) local_port: u16,
    pub(crate) remote_host: Option<String>,
    pub(crate) remote_port: Option<u16>,
    pub(crate) gateway_ports: bool,
    pub(crate) auto_open_browser: bool,
    pub(crate) browser_path: Option<String>,
    pub(crate) tunnel_custom_options: Vec<String>,
    pub(crate) host_key_policy: HostKeyPolicy,
    pub(crate) connect_timeout_seconds: u16,
    pub(crate) server_alive_interval_seconds: u16,
    pub(crate) server_alive_count_max: u16,
    pub(crate) tcp_keep_alive: bool,
    pub(crate) settings_compression: bool,
    pub(crate) target_hop: Option<HostHopSummary>,
    pub(crate) jump_hop: Option<HostHopSummary>,
}

impl ActiveTunnelMeta {
    pub(crate) fn from_tunnel_in_config(tunnel: &Tunnel, config: &Config) -> Self {
        let target = config.hosts.iter().find(|item| item.id == tunnel.host_id);
        let jump = target
            .and_then(|host| host.jump_host_id.as_deref())
            .and_then(|jump_id| config.hosts.iter().find(|item| item.id == jump_id));
        Self {
            name: tunnel.name.clone(),
            host_id: tunnel.host_id.clone(),
            kind: tunnel.kind,
            local_host: tunnel.local.host.clone(),
            local_port: tunnel.local.port,
            remote_host: tunnel.remote.as_ref().map(|item| item.host.clone()),
            remote_port: tunnel.remote.as_ref().map(|item| item.port),
            gateway_ports: tunnel.gateway_ports,
            auto_open_browser: tunnel.auto_open_browser,
            browser_path: tunnel.browser_path.clone(),
            tunnel_custom_options: tunnel.custom_options.clone(),
            host_key_policy: config.settings.host_key_policy,
            connect_timeout_seconds: config.settings.connect_timeout_seconds,
            server_alive_interval_seconds: config.settings.server_alive_interval_seconds,
            server_alive_count_max: config.settings.server_alive_count_max,
            tcp_keep_alive: config.settings.tcp_keep_alive,
            settings_compression: config.settings.compression,
            target_hop: target.map(HostHopSummary::from_host),
            jump_hop: jump.map(HostHopSummary::from_host),
        }
    }

    pub(crate) fn same_route_in_config(&self, tunnel: &Tunnel, config: &Config) -> bool {
        let current = Self::from_tunnel_in_config(tunnel, config);
        self.host_id == current.host_id
            && self.kind == current.kind
            && self.local_host == current.local_host
            && self.local_port == current.local_port
            && self.remote_host == current.remote_host
            && self.remote_port == current.remote_port
            && self.gateway_ports == current.gateway_ports
            && self.auto_open_browser == current.auto_open_browser
            && self.browser_path == current.browser_path
            && self.tunnel_custom_options == current.tunnel_custom_options
            && self.host_key_policy == current.host_key_policy
            && self.connect_timeout_seconds == current.connect_timeout_seconds
            && self.server_alive_interval_seconds == current.server_alive_interval_seconds
            && self.server_alive_count_max == current.server_alive_count_max
            && self.tcp_keep_alive == current.tcp_keep_alive
            && self.settings_compression == current.settings_compression
            && self.target_hop == current.target_hop
            && self.jump_hop == current.jump_hop
    }

    pub(crate) fn endpoints(&self) -> (String, String) {
        let local = format_host_port(&self.local_host, self.local_port);
        let target = self.target_summary();
        match self.kind {
            TunnelType::Remote => (format!("远端 B ({target})"), format!("本机 ({local})")),
            _ => (local, target),
        }
    }

    pub(crate) fn target_summary(&self) -> String {
        match self.kind {
            TunnelType::Dynamic => "SOCKS5 动态代理".into(),
            _ => match (&self.remote_host, self.remote_port) {
                (Some(host), Some(port)) => format_host_port(host, port),
                _ => "未配置".into(),
            },
        }
    }
}

#[derive(Clone, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActiveInstance {
    pub(crate) instance_id: u64,
    pub(crate) tunnel_id: String,
    pub(crate) tunnel_kind: TunnelType,
    pub(crate) gateway_ports: bool,
    pub(crate) target_hostname: Option<String>,
    pub(crate) jump_hostname: Option<String>,
    pub(crate) name: String,
    pub(crate) local_listen: String,
    pub(crate) target_summary: String,
    pub(crate) listen_endpoint: String,
    pub(crate) target_endpoint: String,
    pub(crate) state: String,
    pub(crate) removed_from_config: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) config_drift: Option<String>,
}

impl<F> RuntimeStore<F> {
    pub(crate) fn status(&self, id: &str) -> Option<TunnelStatus> {
        self.entries.get(id).map(|entry| match &entry.phase {
            RuntimePhase::Starting { .. } => status("starting", None, None),
            RuntimePhase::Running {
                started_at_ms,
                channel_warning,
                ..
            } => running_status(
                *started_at_ms,
                entry.reconnect_count,
                channel_warning.clone(),
            ),
            RuntimePhase::Stopping { .. } => status("stopping", None, None),
            RuntimePhase::Reconnecting {
                due, reason, alert, ..
            } => status(
                "reconnecting",
                Some(retry_message(reason, *due)),
                Some(alert.as_str().into()),
            ),
            RuntimePhase::Paused {
                reason,
                attempt,
                alert,
            } => status(
                "paused",
                Some(if *attempt == 0 {
                    format!("自动连接已暂停。{reason}\n请核对配置后手动启动。")
                } else {
                    format!("自动重连已暂停：连续失败 {attempt} 次。\n{reason}\n请手动重试。")
                }),
                Some(
                    if *attempt == 0 {
                        "configuration"
                    } else {
                        alert.as_str()
                    }
                    .into(),
                ),
            ),
            RuntimePhase::Stopped(message) => status("stopped", message.clone(), None),
            RuntimePhase::Error(message) => status("error", Some(message.clone()), None),
        })
    }

    pub(crate) fn is_active(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|entry| {
            matches!(
                entry.phase,
                RuntimePhase::Starting { .. }
                    | RuntimePhase::Running { .. }
                    | RuntimePhase::Stopping { .. }
                    | RuntimePhase::Reconnecting { .. }
            )
        })
    }

    pub(crate) fn set_meta(&mut self, id: &str, meta: ActiveTunnelMeta) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.meta = Some(meta);
        }
    }

    pub(crate) fn set_records(
        &mut self,
        id: &str,
        ticket: &super::StartTicket,
        records: crate::trust::Records,
    ) {
        if self.owns_start(id, ticket)
            && let Some(entry) = self.entries.get_mut(id)
        {
            entry.records = Some(records);
        }
    }

    pub(crate) fn records(&self, id: &str) -> Option<&crate::trust::Records> {
        self.running(id)?;
        self.entries.get(id)?.records.as_ref()
    }

    pub(crate) fn meta(&self, id: &str) -> Option<&ActiveTunnelMeta> {
        self.entries.get(id).and_then(|entry| entry.meta.as_ref())
    }

    pub(crate) fn active_entries(&self) -> Vec<(&str, &ActiveTunnelMeta)> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| {
                self.is_active(id)
                    .then_some(entry.meta.as_ref())
                    .flatten()
                    .map(|meta| (id.as_str(), meta))
            })
            .collect()
    }

    pub(crate) fn active_instances(&self, config: &Config) -> Vec<ActiveInstance> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| {
                let instance_id = match &entry.phase {
                    RuntimePhase::Starting { generation, .. }
                    | RuntimePhase::Running { generation, .. }
                    | RuntimePhase::Stopping { generation, .. }
                    | RuntimePhase::Reconnecting { generation, .. } => *generation,
                    _ => return None,
                };
                let meta = entry.meta.as_ref()?;
                let current_tunnel = config.tunnels.iter().find(|item| item.id == *id);
                let removed_from_config = current_tunnel.is_none();
                let local_endpoint = format_host_port(&meta.local_host, meta.local_port);
                let target_summary = meta.target_summary();
                let (listen_endpoint, target_endpoint) = meta.endpoints();
                let config_drift = if let Some(tunnel) = current_tunnel {
                    (!meta.same_route_in_config(tunnel, config)).then(|| {
                        format!(
                            "运行中参数 ({listen_endpoint} → {target_endpoint}) 与当前配置不一致，停止重启后按新配置生效"
                        )
                    })
                } else {
                    Some(format!(
                        "该实例 ({listen_endpoint} → {target_endpoint}) 已从配置文件移除，但仍在后台运行"
                    ))
                };
                Some(ActiveInstance {
                    instance_id,
                    tunnel_id: id.clone(),
                    tunnel_kind: meta.kind,
                    gateway_ports: meta.gateway_ports,
                    target_hostname: meta.target_hop.as_ref().map(|h| h.hostname.clone()),
                    jump_hostname: meta.jump_hop.as_ref().map(|h| h.hostname.clone()),
                    name: meta.name.clone(),
                    local_listen: local_endpoint,
                    target_summary,
                    listen_endpoint,
                    target_endpoint,
                    state: self.status(id)?.state,
                    removed_from_config,
                    config_drift,
                })
            })
            .collect()
    }

    pub(crate) fn cancel_instance(
        &mut self,
        id: &str,
        expected_instance_id: Option<u64>,
    ) -> Result<CancelInstanceResult<F>, String> {
        if let Some(expected) = expected_instance_id {
            let current = self.entries.get(id).and_then(|entry| match &entry.phase {
                RuntimePhase::Starting { generation, .. }
                | RuntimePhase::Running { generation, .. }
                | RuntimePhase::Stopping { generation, .. }
                | RuntimePhase::Reconnecting { generation, .. } => Some(*generation),
                _ => None,
            });
            if current != Some(expected) {
                return Err("该运行实例已结束或已被新实例替换".into());
            }
        }
        Ok(self.cancel(id))
    }

    pub(crate) fn has_active(&self) -> bool {
        self.entries.keys().any(|id| self.is_active(id))
    }

    pub(crate) fn running(&self, id: &str) -> Option<&F> {
        match self.entries.get(id).map(|entry| &entry.phase) {
            Some(RuntimePhase::Running {
                forward: Some(value),
                ..
            }) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn drain_running(&mut self) -> Vec<F> {
        self.entries
            .drain()
            .filter_map(|(_, entry)| match entry.phase {
                RuntimePhase::Running {
                    forward: Some(forward),
                    ..
                } => Some(forward),
                RuntimePhase::Starting { cancelled, .. } => {
                    cancelled.store(true, Ordering::Release);
                    None
                }
                _ => None,
            })
            .collect()
    }

    pub(crate) fn cancel_starting(&mut self) {
        for entry in self.entries.values_mut() {
            if let RuntimePhase::Starting { cancelled, .. } = &entry.phase {
                cancelled.store(true, Ordering::Release);
            }
        }
    }

    pub(crate) fn clear_inactive(&mut self) {
        self.entries.retain(|_, entry| {
            matches!(
                entry.phase,
                RuntimePhase::Starting { .. }
                    | RuntimePhase::Running { .. }
                    | RuntimePhase::Stopping { .. }
            )
        });
    }
}

pub(super) fn schedule_or_error<F>(
    id: &str,
    entry: &mut RuntimeEntry<F>,
    generation: u64,
    error: String,
    reconnect: bool,
    stage: crate::retry::ErrorStage,
    now: Instant,
) {
    if entry.desired && reconnect {
        entry.attempt = entry.attempt.saturating_add(1);
        let permanent = crate::retry::classify_error_for_stage(&error, stage)
            == crate::retry::ErrorClass::Permanent;
        let alert = crate::retry::alert_kind(&error);
        if permanent || entry.attempt >= crate::retry::MAX_CONSECUTIVE_FAILURES {
            entry.phase = RuntimePhase::Paused {
                reason: error,
                attempt: entry.attempt,
                alert,
            };
        } else {
            entry.reconnect_count = entry.reconnect_count.saturating_add(1);
            entry.phase = RuntimePhase::Reconnecting {
                generation,
                due: now + crate::retry::retry_delay(id, entry.attempt),
                reason: error,
                alert,
            };
        }
    } else {
        let message = match crate::retry::alert_kind(&error) {
            crate::retry::AlertKind::Forward(kind) => format!("{} · {error}", kind.title()),
            _ => error,
        };
        entry.phase = RuntimePhase::Error(message);
    }
}
