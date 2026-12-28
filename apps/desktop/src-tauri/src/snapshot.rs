use std::{collections::HashMap, path::PathBuf, sync::atomic::Ordering};

use serde::Serialize;
use ssh_forward_config::{Config, load};
use ssh_forward_core::known_hosts_path;

use crate::{
    platform::platform_name,
    runtime::{
        ActiveInstance, AppState, SupervisorHealth, TunnelStatus, statuses_by_id, statuses_by_name,
    },
    supervisor,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    path: String,
    version: String,
    platform: String,
    supports_password_auth: bool,
    known_hosts_path: String,
    pub(crate) config: Config,
    statuses: HashMap<String, TunnelStatus>,
    statuses_by_id: HashMap<String, TunnelStatus>,
    active_instances: Vec<ActiveInstance>,
    supervisor: SupervisorHealth,
    scheduler: supervisor::SchedulerStatus,
    stop_epoch: u64,
    config_generation: u64,
    config_epoch: u64,
}

/// 读取当前激活路径的配置，防止既有配置文件消失时静默退化为空配置；
/// 若外部工具（如 CLI 或文本编辑器）修改了文件内容，自动递增 `config_generation` 使旧界面请求失效。
pub(crate) fn load_active_config_snapshot(
    state: &AppState,
) -> Result<(PathBuf, Config, u64, u64), String> {
    let (path, epoch_before, revision_before) = {
        let path_guard = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
        (
            path_guard.clone(),
            state.auto_start_epoch.load(Ordering::Acquire),
            state.config_generation.load(Ordering::Acquire),
        )
    };
    let read = read_config(state, &path);
    let path_guard = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
    if *path_guard != path || state.auto_start_epoch.load(Ordering::Acquire) != epoch_before {
        return Err("配置在读取期间已切换，放弃过期快照".into());
    }
    // A slow disk read must never roll the cache back behind a completed writer.
    if revision_before != state.config_generation.load(Ordering::Acquire) {
        drop(path_guard);
        return reload_if_current(state, path, epoch_before);
    }
    let config = read.inspect_err(|_| revoke_unreadable(state))?;
    let generation = record_loaded_config(state, &path, &config, false);
    Ok((path, config, generation, epoch_before))
}

fn reload_if_current(
    state: &AppState,
    path: PathBuf,
    epoch: u64,
) -> Result<(PathBuf, Config, u64, u64), String> {
    let current = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
    if *current != path || state.auto_start_epoch.load(Ordering::Acquire) != epoch {
        return Err("配置在读取期间已切换，放弃过期快照".into());
    }
    let (config, generation) = read_and_track_config(state, &path)?;
    Ok((path, config, generation, epoch))
}

fn revoke_unreadable(state: &AppState) {
    if let Ok(mut runtime) = state.runtime.lock() {
        runtime.revoke_stale_starts(Err("配置暂不可读，已中止正在进行的握手"), 0, 0);
    }
}

/// The caller holds the path guard across publication and cache update. Readers
/// that overlapped the commit must retry, even if they saw a temporary file gap.
pub(crate) fn record_saved(state: &AppState, path: &std::path::Path, config: &Config) {
    record_loaded_config(state, path, config, true);
}

fn record_loaded_config(
    state: &AppState,
    path: &std::path::Path,
    config: &Config,
    saved: bool,
) -> u64 {
    if path.exists() {
        state.config_seen_on_disk.store(true, Ordering::Release);
    }
    let mut external_changed = false;
    if let Ok(mut cached) = state.last_known_config.lock() {
        if let Some(prev) = cached.as_ref()
            && serde_json::to_string(prev).ok() != serde_json::to_string(config).ok()
        {
            external_changed = true;
        }
        *cached = Some(config.clone());
    }
    if external_changed || saved {
        let generation = state.config_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.revoke_stale_starts(
                Ok(config),
                generation,
                state.auto_start_epoch.load(Ordering::Acquire),
            );
        }
        generation
    } else {
        state.config_generation.load(Ordering::Acquire)
    }
}

/// 在外部已经持有 `ConfigLock` 时重读文件并同步外部变更与存在性检查，防止持锁期间文件被移走重建。
pub(crate) fn read_and_track_config(
    state: &AppState,
    path: &std::path::Path,
) -> Result<(Config, u64), String> {
    let config = read_config(state, path).inspect_err(|_| revoke_unreadable(state))?;
    let generation = record_loaded_config(state, path, &config, false);
    Ok((config, generation))
}

fn read_config(state: &AppState, path: &std::path::Path) -> Result<Config, String> {
    if !path.exists() && state.config_seen_on_disk.load(Ordering::Acquire) {
        return Err(format!(
            "配置文件已丢失或被移走：{}（请恢复原文件或切换配置路径）",
            path.display()
        ));
    }
    load(path).map_err(|error| error.to_string())
}

pub(crate) fn load_active_config(state: &AppState) -> Result<(PathBuf, Config, u64), String> {
    load_active_config_snapshot(state)
        .map(|(path, config, generation, _)| (path, config, generation))
}

/// 按名称从磁盘或最近缓存解析隧道 ID（允许在配置文件暂时损坏/消失时仍能停止单项）。
pub(crate) fn resolve_tunnel_id_for_stop(
    state: &AppState,
    id: Option<&str>,
    name: &str,
) -> Result<String, String> {
    if let Some(id) = id.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(id.to_owned());
    }
    if let Ok((_, config, _)) = load_active_config(state)
        && let Some(tunnel) = config.tunnels.iter().find(|item| item.name == name)
    {
        return Ok(tunnel.id.clone());
    }
    if let Ok(cached) = state.last_known_config.lock()
        && let Some(config) = cached.as_ref()
        && let Some(tunnel) = config.tunnels.iter().find(|item| item.name == name)
    {
        return Ok(tunnel.id.clone());
    }
    Err(format!("未找到 Tunnel '{name}'"))
}

fn redact_snapshot_config(mut config: Config) -> Config {
    for host in &mut config.hosts {
        host.auth.encrypted_password = None;
        host.auth.credential_id = None;
    }
    config
}

pub(crate) fn load_snapshot(state: &AppState) -> Result<Snapshot, String> {
    let (path, config, config_generation) = load_active_config(state)?;
    build_snapshot_from_loaded(state, &path, config, config_generation)
}

pub(crate) fn build_snapshot_from_loaded(
    state: &AppState,
    path: &std::path::Path,
    config: Config,
    config_generation: u64,
) -> Result<Snapshot, String> {
    let (statuses, statuses_by_id_map, active_instances) = state
        .runtime
        .lock()
        .map_err(|_| "Tunnel 运行时锁不可用")
        .map(|runtime| {
            (
                statuses_by_name(&runtime, &config),
                statuses_by_id(&runtime, &config),
                runtime.active_instances(&config),
            )
        })?;
    let supervisor = state
        .supervisor_health
        .lock()
        .map_err(|_| "Supervisor 状态锁不可用")?
        .clone();
    let scheduler = supervisor::scheduler_status(state);
    let stop_epoch = state.stop_epoch.load(Ordering::Acquire);
    Ok(Snapshot {
        path: path.display().to_string(),
        version: env!("CARGO_PKG_VERSION").into(),
        platform: platform_name().into(),
        supports_password_auth: cfg!(windows),
        known_hosts_path: known_hosts_path(path).display().to_string(),
        config: redact_snapshot_config(config),
        statuses,
        statuses_by_id: statuses_by_id_map,
        active_instances,
        supervisor,
        scheduler,
        stop_epoch,
        config_generation,
        config_epoch: state.auto_start_epoch.load(Ordering::Acquire),
    })
}
