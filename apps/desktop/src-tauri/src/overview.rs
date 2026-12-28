use std::{
    collections::HashMap,
    sync::{LazyLock, atomic::Ordering},
    time::Instant,
};

use serde::Serialize;
use ssh_forward_config::{AuthType, Config, HostKeyPolicy, TunnelType};

use crate::{
    runtime::{
        ActiveTunnelMeta, AppState, HostHopSummary, TunnelStatus, format_host_port, now_unix_ms,
        status,
    },
    tcp::{self, Connection},
};

static SESSION: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());
static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);
const DETAIL_LIMIT: usize = 512;
const SAMPLE_LIMIT: usize = 2048;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Overview {
    session: &'static str,
    config_epoch: u64,
    config_generation: u64,
    observed_at: u64,
    monotonic_ms: u64,
    warnings: Vec<String>,
    tcp_supported: bool,
    items: Vec<Forward>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Hop {
    endpoint: String,
    auth: AuthType,
}

fn hop(h: &HostHopSummary) -> Hop {
    Hop {
        endpoint: format_host_port(&h.hostname, h.port),
        auth: h.auth_kind.clone(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Transport {
    sent: String,
    received: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Forward {
    id: String,
    name: String,
    kind: TunnelType,
    instance_id: Option<u64>,
    status: TunnelStatus,
    source: Option<&'static str>,
    removed: bool,
    listen: String,
    target: String,
    planned: Option<String>,
    jump: Option<Hop>,
    destination: Option<Hop>,
    policy: HostKeyPolicy,
    records: Option<crate::trust::Records>,
    gateway: bool,
    pid: Option<u32>,
    transport: Option<Transport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_note: Option<&'static str>,
    service_count: Option<usize>,
    other_count: usize,
    truncated: usize,
    note: Option<String>,
    connections: Vec<Connection>,
}

struct Owner {
    index: usize,
    primary: u32,
    pids: Vec<u32>,
    #[cfg(windows)]
    direct: Option<ssh_forward_ssh::DirectTransport>,
    meta: ActiveTunnelMeta,
}

impl Owner {
    fn owns_transport(&self, pid: u32) -> bool {
        #[cfg(windows)]
        if let Some(info) = self.direct {
            return pid == info.pid;
        }
        self.meta.jump_hop.is_none() == (self.primary == pid)
    }

    #[cfg(windows)]
    fn annotate(&self, connection: &mut Connection, transport: Option<&Transport>) {
        let Some(direct) = self.direct else {
            return;
        };
        if connection.pid != direct.pid
            || connection.role != "transport"
            || connection.state != "ESTABLISHED"
        {
            return;
        }
        let counters = &mut connection.counters;
        if let Some(bytes) = transport {
            counters.byte_source = Some("ssh");
            counters.rx = Some(bytes.received.clone());
            counters.tx = Some(bytes.sent.clone());
            counters.data_note = None;
        }
        counters.rtt_us = direct.rtt_us;
        counters.retransmitted_bytes = direct.retransmitted_bytes;
        if direct.rtt_us.is_some() && direct.retransmitted_bytes.is_some() {
            counters.path_note = None;
        }
    }
}

fn project(id: &str, meta: &ActiveTunnelMeta, status: TunnelStatus) -> Forward {
    let local = format_host_port(&meta.local_host, meta.local_port);
    let other = meta.target_summary();
    let (listen, target) = match meta.kind {
        TunnelType::Remote => (other, local),
        _ => (local, other),
    };
    Forward {
        id: id.to_owned(),
        name: meta.name.clone(),
        kind: meta.kind,
        instance_id: None,
        status,
        source: None,
        removed: false,
        listen,
        target,
        planned: None,
        jump: meta.jump_hop.as_ref().map(hop),
        destination: meta.target_hop.as_ref().map(hop),
        policy: meta.host_key_policy,
        records: None,
        gateway: meta.gateway_ports,
        pid: None,
        transport: None,
        transport_note: None,
        service_count: None,
        other_count: 0,
        truncated: 0,
        note: None,
        connections: Vec::new(),
    }
}

fn collect(state: &AppState, config: &Config) -> Result<(Vec<Forward>, Vec<Owner>), String> {
    let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
    let mut items = Vec::new();
    let mut owners = Vec::new();
    let configured: HashMap<_, _> = config.tunnels.iter().map(|t| (t.id.as_str(), t)).collect();
    let active = runtime.active_instances(config);
    for instance in active {
        let id = &instance.tunnel_id;
        let (Some(meta), Some(mut status)) = (runtime.meta(id).cloned(), runtime.status(id)) else {
            continue;
        };
        status.config_drift = instance.config_drift;
        let mut item = project(id, &meta, status);
        item.instance_id = Some(instance.instance_id);
        item.source = runtime.origin(id);
        item.removed = instance.removed_from_config;
        if let Some(tunnel) = configured.get(id.as_str()) {
            if item.status.config_drift.is_some() {
                let (listen, target) =
                    ActiveTunnelMeta::from_tunnel_in_config(tunnel, config).endpoints();
                item.planned = Some(format!("{listen} → {target}"));
            }
            item.name.clone_from(&tunnel.name);
        }
        if item.status.state == "running" {
            item.records = runtime.records(id).cloned();
            if let Some(forward) = runtime.running_mut(id, item.instance_id)
                && matches!(forward.is_running(), Ok(true))
            {
                item.pid = Some(forward.id());
                item.transport = forward.transport_bytes().map(|(sent, received)| Transport {
                    sent: sent.to_string(),
                    received: received.to_string(),
                });
                #[cfg(windows)]
                {
                    item.transport_note = forward.transport_note();
                }
                owners.push(Owner {
                    index: items.len(),
                    primary: forward.id(),
                    pids: forward.managed_process_ids(),
                    #[cfg(windows)]
                    direct: forward.direct_transport(),
                    meta,
                });
            } else {
                item.note = Some("SSH 进程已退出或正在巡检，暂无法确认 TCP 归属".into());
            }
        }
        items.push(item);
    }
    for tunnel in &config.tunnels {
        if runtime.is_active(&tunnel.id) {
            continue;
        }
        let meta = ActiveTunnelMeta::from_tunnel_in_config(tunnel, config);
        let state = runtime
            .status(&tunnel.id)
            .unwrap_or_else(|| status("stopped", None, None));
        let mut item = project(&tunnel.id, &meta, state);
        item.source = runtime.origin(&tunnel.id);
        items.push(item);
    }
    Ok((items, owners))
}

fn attach(items: &mut [Forward], owners: &[Owner]) -> Vec<String> {
    if owners.is_empty() {
        return Vec::new();
    }
    let table = tcp::snapshot();
    let mut slots = HashMap::new();
    for owner in owners {
        for pid in &owner.pids {
            slots.insert(*pid, owner);
        }
        if table.covers(&owner.meta.local_host) {
            items[owner.index].service_count = Some(0);
        }
    }
    let mut available = SAMPLE_LIMIT;
    for row in table.rows {
        let Some(owner) = slots.get(&row.pid) else {
            continue;
        };
        let item = &mut items[owner.index];
        let include = item.connections.len() < DETAIL_LIMIT && available > 0;
        let connection = tcp::describe(
            &row,
            &owner.meta,
            row.pid == owner.primary,
            owner.owns_transport(row.pid),
            include,
        );
        if connection.role == "ambiguous" {
            if connection.state == "ESTABLISHED" {
                item.service_count = None;
            }
            item.other_count += 1;
            continue;
        }
        if connection.role == "other" {
            item.other_count += 1;
            continue;
        }
        if connection.role == "service"
            && connection.state == "ESTABLISHED"
            && let Some(count) = &mut item.service_count
        {
            *count += 1;
        }
        if include {
            #[cfg(windows)]
            let connection = {
                let mut connection = connection;
                owner.annotate(&mut connection, item.transport.as_ref());
                connection
            };
            item.connections.push(connection);
            available -= 1;
        } else {
            item.truncated += 1;
        }
    }
    table.warnings
}

pub(crate) fn sample(state: &AppState) -> Result<Overview, String> {
    let epoch = state.auto_start_epoch.load(Ordering::Acquire);
    let generation = state.config_generation.load(Ordering::Acquire);
    let config = state
        .last_known_config
        .lock()
        .map_err(|_| "配置缓存不可用")?
        .clone()
        .unwrap_or_default();
    let (mut items, owners) = collect(state, &config)?;
    // Timestamp the counters before querying TCP/EStats: variable system-table
    // latency must not change the interval used for the SSH rates.
    let monotonic_ms = CLOCK.elapsed().as_millis() as u64;
    let observed_at = now_unix_ms();
    let warnings = attach(&mut items, &owners);
    // Never let a slow table read project a stopped or replaced instance as current.
    let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
    for owner in &owners {
        let item = &mut items[owner.index];
        if !runtime
            .running_mut(&item.id, item.instance_id)
            .is_some_and(|forward| {
                if forward.id() != owner.primary || !matches!(forward.is_running(), Ok(true)) {
                    return false;
                }
                let current = forward.managed_process_ids();
                owner.pids.iter().all(|pid| current.contains(pid))
            })
        {
            item.connections.clear();
            item.transport = None;
            item.records = None;
            item.other_count = 0;
            item.truncated = 0;
            item.service_count = None;
            item.pid = None;
            item.note = Some("采样期间实例已变化，等待下次刷新".into());
        }
    }
    if state.auto_start_epoch.load(Ordering::Acquire) != epoch
        || state.config_generation.load(Ordering::Acquire) != generation
    {
        return Err("配置正在更新，等待下次采样".into());
    }
    items.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    Ok(Overview {
        session: SESSION.as_str(),
        config_epoch: epoch,
        config_generation: generation,
        observed_at,
        monotonic_ms,
        warnings,
        tcp_supported: cfg!(windows),
        items,
    })
}

#[tauri::command]
pub(crate) async fn get_connection_overview(
    state: tauri::State<'_, AppState>,
) -> Result<Overview, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || sample(&state))
        .await
        .map_err(|_| "连接总览采样失败")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_uses_explicit_fields_and_does_not_serialize_login_material() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "version":2,"hosts":[{
                "id":"h", "name":"h", "hostname":"2001:db8::a", "port":22,
                "username":"sensitive_user", "auth":{"type":"private_key",
                "private_key":"sensitive_path"}, "proxy_command":"sensitive_proxy"
            }],
            "tunnels":[{"id":"id","host_id":"h","name":"reverse","type":"remote",
                "remote":{"host":"::1","port":9020},"local":{"host":"127.0.0.1","port":3000},
                "browser_path":"sensitive_url"
            }]
        }))
        .unwrap();
        let meta = ActiveTunnelMeta::from_tunnel_in_config(&config.tunnels[0], &config);
        let item = project("id", &meta, status("running", None, None));
        assert_eq!(item.listen, "[::1]:9020");
        assert_eq!(item.target, "127.0.0.1:3000");
        let data = serde_json::to_string(&item).unwrap();
        assert!(!data.contains("sensitive_"));
        assert!(data.contains("[2001:db8::a]:22"));
    }
}
