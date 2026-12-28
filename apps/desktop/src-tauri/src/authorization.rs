use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

use serde::Serialize;
use sha2::{Digest, Sha256};
use ssh_forward_config::{Config, HostKeyPolicy, load};
use ssh_forward_core::known_hosts_path;

use crate::{
    platform,
    runtime::{ActiveTunnelMeta, AppState},
    supervisor,
};

type Routes = BTreeMap<String, String>;

pub(crate) fn candidate(path: &str) -> Result<(PathBuf, Config), String> {
    if path.trim().is_empty() {
        return Err("配置文件路径不能为空".into());
    }
    let path = Path::new(path.trim())
        .canonicalize()
        .map_err(|error| format!("配置文件不存在或无法访问（{error}）"))?;
    if !path.is_file() {
        return Err("配置路径必须指向文件".into());
    }
    let config = load(&path).map_err(|error| error.to_string())?;
    Ok((path, config))
}

pub(crate) fn same_file(current: &Path, candidate: &Path) -> bool {
    current == candidate
        || current
            .canonicalize()
            .is_ok_and(|actual| actual == candidate)
}

fn digest(value: impl Serialize) -> String {
    let bytes = serde_json::to_vec(&value).expect("serializable configuration");
    format!("{:x}", Sha256::digest(bytes))
}

/// Persist only route digests in application preferences, never in the switched file.
/// A grant includes the trust directory, both credentials, endpoints and policy.
fn routes(path: &Path, config: &Config) -> Routes {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let mut result = Routes::new();
    for tunnel in config.tunnels.iter().filter(|t| t.enabled && t.auto_start) {
        let Some(host) = config
            .hosts
            .iter()
            .find(|h| h.enabled && h.id == tunnel.host_id)
        else {
            continue;
        };
        let jump = host
            .jump_host_id
            .as_ref()
            .and_then(|id| config.hosts.iter().find(|h| &h.id == id));
        let fingerprint = digest((
            "route-v1",
            canonical.to_string_lossy(),
            &config.settings,
            tunnel,
            host,
            jump,
        ));
        result.insert(tunnel.id.clone(), fingerprint);
    }
    result
}

pub(crate) fn on_launch(
    state: &AppState,
    path: &Path,
    config: &Config,
) -> crate::runtime_support::ApprovedAutoStartMap {
    let approved = platform::read_startup_routes(&state.preferences_path).unwrap_or_default();
    let digests = routes(path, config);
    let mut map = supervisor::approved_auto_start_map(config);
    map.retain(|id, _| digests.get(id).is_some_and(|hash| approved.contains(hash)));
    map
}

/// Only carry forward an already approved route or a user edit enabling this tunnel.
/// Saving an unrelated field must never grant an imported or externally changed route.
pub(crate) fn track_edit(state: &AppState, path: &Path, original: &Config, edited: &Config) {
    if state.preferences_path.as_os_str().is_empty() {
        return;
    }
    let before = routes(path, original);
    let after = routes(path, edited);
    if before == after {
        return;
    }
    let saved = platform::update_startup_routes(&state.preferences_path, |approved| {
        *approved = after
            .into_iter()
            .filter(|(id, _)| {
                before.get(id).is_some_and(|hash| approved.contains(hash))
                    || !original.tunnels.iter().any(|t| t.id == *id && t.auto_start)
            })
            .map(|(_, hash)| hash)
            .collect();
    });
    if saved.is_err()
        && let Ok(mut health) = state.supervisor_health.lock()
    {
        health.message = Some("配置已保存，但未能更新自启授权。请在全局设置中重新确认。".into());
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SwitchPreview {
    approval: String,
    same_file: bool,
    known_hosts_path: String,
    shared_trust: bool,
    host_key_policy: HostKeyPolicy,
    routes: Vec<String>,
}

fn preview(path: &Path, config: &Config, current: &Path) -> SwitchPreview {
    let known = known_hosts_path(path);
    let current = current
        .canonicalize()
        .unwrap_or_else(|_| current.to_owned());
    let approved = supervisor::auto_start_ids(config);
    let routes = config
        .tunnels
        .iter()
        .filter(|t| approved.contains(&t.id))
        .map(|t| {
            let meta = ActiveTunnelMeta::from_tunnel_in_config(t, config);
            let (listen, target) = meta.endpoints();
            let hops = meta
                .jump_hop
                .iter()
                .chain(meta.target_hop.iter())
                .map(|h| crate::runtime::format_host_port(&h.hostname, h.port))
                .collect::<Vec<_>>()
                .join(" → ");
            let browser = if t.auto_open_browser {
                " · 自动打开浏览器"
            } else {
                ""
            };
            format!("{} · {hops} · {listen} → {target}{browser}", t.name)
        })
        .collect();
    SwitchPreview {
        approval: digest((
            "switch-v1",
            path.to_string_lossy(),
            config,
            current.to_string_lossy(),
        )),
        same_file: same_file(&current, path),
        shared_trust: known_hosts_path(&current) == known,
        known_hosts_path: known.display().to_string(),
        host_key_policy: config.settings.host_key_policy,
        routes,
    }
}

pub(crate) fn grants(
    path: &Path,
    config: &Config,
    current: &Path,
    approval: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    if let Some(token) = approval {
        if token != preview(path, config, current).approval {
            return Err("待切换配置已变更，请重新预览后再授权自启".into());
        }
        return Ok(Some(routes(path, config).into_values().collect()));
    }
    Ok((!same_file(current, path)).then(Vec::new))
}

#[derive(Serialize)]
pub(crate) struct StartupStatus {
    eligible: usize,
    approved: Vec<String>,
    stored: usize,
}

fn require_current(state: &AppState, epoch: u64, generation: u64) -> Result<(), String> {
    if state.auto_start_epoch.load(Ordering::Acquire) != epoch
        || state.config_generation.load(Ordering::Acquire) != generation
    {
        return Err("配置已变化，请刷新后再核对自启授权".into());
    }
    Ok(())
}

pub(crate) fn startup_status(
    state: &AppState,
    epoch: u64,
    generation: u64,
) -> Result<StartupStatus, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    require_current(state, epoch, generation)?;
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = state
        .last_known_config
        .lock()
        .map_err(|_| "配置缓存不可用")?
        .clone()
        .ok_or("配置尚未就绪")?;
    let grants = platform::read_startup_routes(&state.preferences_path)?;
    let hashes = routes(&path, &config);
    let approved = config
        .tunnels
        .iter()
        .filter(|t| hashes.get(&t.id).is_some_and(|hash| grants.contains(hash)))
        .map(|t| t.name.clone())
        .collect();
    require_current(state, epoch, generation)?;
    Ok(StartupStatus {
        eligible: hashes.len(),
        approved,
        stored: grants.len(),
    })
}

pub(crate) fn revoke_startup(state: &AppState, epoch: u64, generation: u64) -> Result<(), String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    require_current(state, epoch, generation)?;
    // This action revokes saved grants, queued work and the first handshake.
    // Established tunnels and their ordinary reconnect policy have their own lifetime.
    platform::update_startup_routes(&state.preferences_path, Vec::clear)?;
    state
        .auto_start_cancelled_epoch
        .store(epoch, Ordering::Release);
    *state
        .approved_auto_start
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some((epoch, Default::default()));
    state
        .pending_starts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|request| !request.source.needs_auto_start());
    state
        .runtime
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .revoke_initial_starts();
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_startup_authorization(
    epoch: u64,
    generation: u64,
    state: tauri::State<'_, AppState>,
) -> Result<StartupStatus, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || startup_status(&state, epoch, generation))
        .await
        .map_err(|_| "读取自启授权失败")?
}

#[tauri::command]
pub(crate) async fn revoke_startup_authorization(
    epoch: u64,
    generation: u64,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || revoke_startup(&state, epoch, generation))
        .await
        .map_err(|_| "撤销自启授权失败")?
}

#[tauri::command]
pub(crate) async fn preview_config_switch(
    path: String,
    state: tauri::State<'_, AppState>,
) -> Result<SwitchPreview, String> {
    let current = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (candidate, config) = candidate(&path)?;
        Ok(preview(&candidate, &config, &current))
    })
    .await
    .map_err(|_| "预览配置失败")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_and_canonical_spellings_do_not_reapply_startup() {
        let root = std::env::temp_dir();
        let path = root.join(format!("sf-{}.json", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"{}").unwrap();
        let canonical = path.canonicalize().unwrap();
        assert!(same_file(&path, &canonical));
        assert_eq!(
            grants(&canonical, &Config::default(), &path, None).unwrap(),
            None
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn switch_requires_matching_destination_and_policy() {
        let a = Path::new("a.json");
        let b = Path::new("b.json");
        let mut config = Config::default();
        let token = preview(b, &config, a).approval;
        assert_eq!(grants(b, &config, a, None).unwrap(), Some(vec![]));
        assert!(grants(b, &config, a, Some(&token)).is_ok());
        assert!(grants(a, &config, a, Some(&token)).is_err());
        config.settings.host_key_policy = HostKeyPolicy::Strict;
        assert!(grants(b, &config, a, Some(&token)).is_err());
    }
}
