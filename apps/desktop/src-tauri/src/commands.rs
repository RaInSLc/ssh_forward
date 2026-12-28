use std::path::PathBuf;

use ssh_forward_config::{Host, Settings, Tunnel, load, validate};
use ssh_forward_core::{
    remove_host_in_config, remove_tunnel_in_config, upsert_host_in_config, upsert_tunnel_in_config,
};
use tauri::{AppHandle, State};

use crate::{
    commands_support::{
        ensure_host_has_no_active_tunnels, find_host, find_tunnel, stop_by_id, with_locked_config,
    },
    diagnostics::remove_tunnel_logs,
    inputs::{HostInput, SettingsInput, TunnelInput, host_draft, tunnel_draft},
    orchestration::{PendingStart, StartSource, open_verified, start_by_id_verified},
    platform::save_config_path,
    runtime::{ActiveTunnelMeta, AppState},
    snapshot::{Snapshot, load_snapshot},
    supervisor,
};

#[tauri::command]
pub(crate) async fn check_ssh_key_tools() -> Result<crate::key_provisioning::ToolStatus, String> {
    tauri::async_runtime::spawn_blocking(crate::key_provisioning::check_tools)
        .await
        .map_err(|error| format!("密钥工具探测后台任务失败：{error}"))?
}

#[tauri::command]
pub(crate) async fn prepare_ssh_key(
    input: crate::key_provisioning::PrepareKeyInput,
) -> Result<crate::key_provisioning::KeyInfo, String> {
    tauri::async_runtime::spawn_blocking(move || crate::key_provisioning::prepare_key(input))
        .await
        .map_err(|error| format!("密钥准备后台任务失败：{error}"))?
}

#[tauri::command]
pub(crate) async fn get_snapshot(state: State<'_, AppState>) -> Result<Snapshot, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || load_snapshot(&state))
        .await
        .map_err(|error| format!("读取配置快照失败：{error}"))?
}

#[tauri::command]
pub(crate) fn get_available_port(host: Option<String>) -> Result<u16, String> {
    let host = normalize_bind_host(host)?;
    let listener = std::net::TcpListener::bind((host.as_str(), 0))
        .map_err(|error| format!("无法分配空闲端口: {error}"))?;
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|error| format!("无法获取端口号: {error}"))
}

fn normalize_bind_host(host: Option<String>) -> Result<String, String> {
    let host = host.unwrap_or_else(|| "127.0.0.1".into());
    let host = host
        .trim()
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host.trim())
        .to_ascii_lowercase();
    if host == "localhost" || host.parse::<std::net::IpAddr>().is_ok() {
        Ok(host)
    } else {
        Err("端口探测仅支持合法 IP 地址或 localhost".into())
    }
}

// Network paths, file locks, and child process checks can block the WebView's thread.
async fn background<T: Send + 'static>(
    state: State<'_, AppState>,
    job: impl FnOnce(&AppState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || job(&state))
        .await
        .map_err(|_| "后台操作被取消，请刷新查看当前状态")?
}

#[tauri::command]
pub(crate) async fn set_config_path(
    path: String,
    approval: Option<String>,
    state: State<'_, AppState>,
) -> Result<Snapshot, String> {
    background(state, move |state| {
        let _operation = state
            .config_operation
            .lock()
            .map_err(|_| "配置操作锁不可用")?;
        let (candidate, loaded) = crate::authorization::candidate(&path)?;
        let mut path_guard = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
        let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
        if runtime.has_active() {
            return Err("切换配置文件前必须停止所有 Tunnel".into());
        }
        let same_file = crate::authorization::same_file(&path_guard, &candidate);
        let grants =
            crate::authorization::grants(&candidate, &loaded, &path_guard, approval.as_deref())?;
        save_config_path(&state.preferences_path, &candidate, grants)?;
        let apply_auto = !same_file && approval.is_some();
        let generation = state
            .config_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        let new_epoch = state
            .auto_start_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        if !apply_auto {
            state
                .auto_start_cancelled_epoch
                .store(new_epoch, std::sync::atomic::Ordering::Release);
        }
        state
            .config_seen_on_disk
            .store(true, std::sync::atomic::Ordering::Release);
        if let Ok(mut cached) = state.last_known_config.lock() {
            *cached = Some(loaded.clone());
        }
        if let Ok(mut approved) = state.approved_auto_start.lock() {
            let allowed = if apply_auto {
                supervisor::approved_auto_start_map(&loaded)
            } else {
                Default::default()
            };
            *approved = Some((new_epoch, allowed));
        }
        runtime.clear_inactive();
        *path_guard = candidate.clone();
        drop(runtime);
        drop(path_guard);
        supervisor::clear_pending(state);
        crate::snapshot::build_snapshot_from_loaded(state, &candidate, loaded, generation)
    })
    .await
}

#[tauri::command]
pub(crate) async fn validate_config(
    path: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    background(state, move |state| {
        let config = match path {
            Some(path) if !path.trim().is_empty() => {
                let candidate = PathBuf::from(path.trim());
                if !candidate.exists() {
                    return Err(format!("配置文件不存在：{}", candidate.display()));
                }
                load(&candidate).map_err(|error| error.to_string())?
            }
            _ => load_snapshot(state)?.config,
        };
        validate(&config).map_err(|error| error.to_string())?;
        Ok("配置校验通过".into())
    })
    .await
}

#[tauri::command]
pub(crate) async fn save_settings(
    input: SettingsInput,
    expected_path: Option<String>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<Settings, String> {
    background(state, move |state| {
        if expected_path
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
            || expected_generation.is_none()
        {
            return Err("缺少配置文件和修订基线，请刷新后重试".into());
        }
        with_locked_config(
            state,
            expected_path.as_deref(),
            expected_generation,
            |_, config| {
                input.apply_to(&mut config.settings);
                validate(config).map_err(|error| error.to_string())?;
                Ok(config.settings.clone())
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn create_host(
    input: HostInput,
    expected_path: Option<String>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<Host, String> {
    background(state, move |state| {
        with_locked_config(
            state,
            expected_path.as_deref(),
            expected_generation,
            |_, config| {
                upsert_host_in_config(config, None, host_draft(input)?)
                    .map_err(|error| error.to_string())
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn edit_host(
    original_name: String,
    id: Option<String>,
    input: HostInput,
    expected_path: Option<String>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<Host, String> {
    background(state, move |state| {
        with_locked_config(
            state,
            expected_path.as_deref(),
            expected_generation,
            |_, config| {
                let host = find_host(config, id.as_deref(), &original_name)?;
                let current_name = host.name.clone();
                ensure_host_has_no_active_tunnels(state, config, &host.id, "编辑")?;
                upsert_host_in_config(config, Some(&current_name), host_draft(input)?)
                    .map_err(|error| error.to_string())
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_host(
    name: String,
    id: Option<String>,
    expected_path: Option<String>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    background(state, move |state| {
        with_locked_config(
            state,
            expected_path.as_deref(),
            expected_generation,
            |_, config| {
                let host = find_host(config, id.as_deref(), &name)?;
                let current_name = host.name.clone();
                ensure_host_has_no_active_tunnels(state, config, &host.id, "删除")?;
                remove_host_in_config(config, &current_name).map_err(|error| error.to_string())
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn create_tunnel(
    input: TunnelInput,
    expected_path: Option<String>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<Tunnel, String> {
    background(state, move |state| {
        with_locked_config(
            state,
            expected_path.as_deref(),
            expected_generation,
            |_, config| {
                upsert_tunnel_in_config(config, None, tunnel_draft(input)?)
                    .map_err(|error| error.to_string())
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn edit_tunnel(
    original_name: String,
    id: Option<String>,
    input: TunnelInput,
    expected_path: Option<String>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<Tunnel, String> {
    background(state, move |state| {
        with_locked_config(
            state,
            expected_path.as_deref(),
            expected_generation,
            |_, config| {
                let tunnel = find_tunnel(config, id.as_deref(), &original_name)?;
                if state
                    .runtime
                    .lock()
                    .map_err(|_| "Tunnel 运行时锁不可用")?
                    .is_active(&tunnel.id)
                {
                    return Err("请先停止 Tunnel 再编辑".into());
                }
                let current_name = tunnel.name.clone();
                upsert_tunnel_in_config(config, Some(&current_name), tunnel_draft(input)?)
                    .map_err(|error| error.to_string())
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_tunnel(
    name: String,
    id: Option<String>,
    expected_path: Option<String>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut stopped = false;
        let (tid, path) = with_locked_config(
            &state,
            expected_path.as_deref(),
            expected_generation,
            |path, config| {
                let tunnel = find_tunnel(config, id.as_deref(), &name)?;
                let tid = tunnel.id.clone();
                let current_name = tunnel.name.clone();
                let was_active = state
                    .runtime
                    .lock()
                    .is_ok_and(|runtime| runtime.is_active(&tid));
                stop_by_id(&state, &tid, None)?;
                stopped = was_active;
                remove_tunnel_in_config(config, &current_name)
                    .map_err(|error| error.to_string())?;
                Ok((tid, path.to_path_buf()))
            },
        )
        .map_err(|error| {
            if stopped {
                format!("运行中的 Tunnel 实例已停止，未能确认配置删除结果，已保留日志。{error}")
            } else {
                error
            }
        })?;
        remove_tunnel_logs(&path, &tid);
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err("删除 Tunnel 任务被取消".into()))
}

// 异步命令：手动启动内部的 wait_until_ready 最多等待 30 秒，
// 同步命令会在主线程执行并冻结整个 UI（包括状态轮询），
// 因此放到阻塞线程池执行，让「启动中」状态能实时刷新到界面。
#[tauri::command]
pub(crate) async fn start_tunnel(
    name: String,
    id: Option<String>,
    expected_stop_epoch: Option<u64>,
    expected_generation: Option<u64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state
            .config_operation
            .lock()
            .map_err(|_| "配置操作锁不可用")?;
        let (_, config, generation, epoch) = crate::snapshot::load_active_config_snapshot(&state)?;
        if expected_generation.is_some_and(|expected| expected != generation) {
            return Err("配置已变更，请刷新后重试".into());
        }
        let tunnel = find_tunnel(&config, id.as_deref(), &name)?.clone();
        let request = PendingStart {
            source: StartSource::Manual,
            generation,
            epoch,
            stop_epoch: expected_stop_epoch
                .unwrap_or_else(|| state.stop_epoch.load(std::sync::atomic::Ordering::Acquire)),
            meta: ActiveTunnelMeta::from_tunnel_in_config(&tunnel, &config),
            id: tunnel.id,
        };
        drop(_operation);
        start_by_id_verified(&state, request)
    })
    .await
    .unwrap_or_else(|_| Err("Tunnel 启动任务被取消".into()))
}

#[tauri::command]
pub(crate) async fn open_tunnel_in_browser(
    name: String,
    id: Option<String>,
    instance_id: Option<u64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    background(state, move |state| {
        let (_, config, _) = crate::snapshot::load_active_config(state)?;
        let tunnel = find_tunnel(&config, id.as_deref(), &name)?.clone();
        open_verified(state, tunnel, instance_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn stop_tunnel(
    name: String,
    id: Option<String>,
    instance_id: Option<u64>,
    expected_stop_epoch: Option<u64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(expected) = expected_stop_epoch {
            let current = state.stop_epoch.load(std::sync::atomic::Ordering::Acquire);
            if current != expected {
                return Err("停止操作已过期，请刷新后重试".into());
            }
        }
        let tunnel_id = crate::snapshot::resolve_tunnel_id_for_stop(&state, id.as_deref(), &name)?;
        stop_by_id(&state, &tunnel_id, instance_id)
    })
    .await
    .unwrap_or_else(|_| Err("停止 Tunnel 任务被取消".into()))
}

#[tauri::command]
#[allow(unreachable_code)]
pub(crate) async fn restart_app(state: State<'_, AppState>, app: AppHandle) -> Result<(), String> {
    let state = state.inner().clone();
    let _ = tauri::async_runtime::spawn_blocking(move || crate::runtime::cleanup_forwards(&state))
        .await;
    app.restart();
    Ok(())
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
