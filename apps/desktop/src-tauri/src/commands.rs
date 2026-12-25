use std::path::{Path, PathBuf};

use ssh_forward_config::{Config, ConfigLock, Host, Settings, Tunnel, load, validate};
use ssh_forward_core::{remove_host, remove_tunnel, tunnel_log_path, upsert_host, upsert_tunnel};
use tauri::{AppHandle, State};

use crate::{
    diagnostics::{read_log_tail, remove_tunnel_logs},
    inputs::{HostInput, SettingsInput, TunnelInput, host_draft, tunnel_draft},
    orchestration::{StartSource, start_by_id},
    platform::{open_in_browser, save_config_path},
    runtime::{AppState, ForwardControl},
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
pub(crate) async fn deploy_host_public_key(
    host_id: String,
    private_key_path: String,
    state: State<'_, AppState>,
) -> Result<crate::key_provisioning::DeployResult, String> {
    let state = state.inner().clone();
    // SSH 部署会等待远端进程，不能占用处理窗口事件的线程。
    tauri::async_runtime::spawn_blocking(move || {
        crate::key_provisioning::deploy_key(&state, &host_id, &private_key_path)
    })
    .await
    .map_err(|error| format!("公钥部署后台任务失败：{error}"))?
}

#[tauri::command]
pub(crate) async fn verify_host_private_key(
    host_id: String,
    private_key_path: String,
    state: State<'_, AppState>,
) -> Result<crate::key_provisioning::KeyInfo, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::key_provisioning::verify_key(&state, &host_id, &private_key_path)
    })
    .await
    .map_err(|error| format!("私钥验证后台任务失败：{error}"))?
}

#[tauri::command]
pub(crate) async fn commit_host_private_key(
    host_id: String,
    private_key_path: String,
    remove_stored_password: bool,
    state: State<'_, AppState>,
) -> Result<crate::key_provisioning::KeyInfo, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::key_provisioning::commit_key(
            &state,
            &host_id,
            &private_key_path,
            remove_stored_password,
        )
    })
    .await
    .map_err(|error| format!("私钥认证提交后台任务失败：{error}"))?
}

fn config_path(state: &AppState) -> Result<PathBuf, String> {
    state
        .config_path
        .lock()
        .map(|path| path.clone())
        .map_err(|_| "配置路径锁不可用".into())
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

#[tauri::command]
pub(crate) fn set_config_path(
    path: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<Snapshot, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let candidate = PathBuf::from(path.trim());
    if candidate.as_os_str().is_empty() {
        return Err("配置文件路径不能为空".into());
    }
    let candidate = candidate
        .canonicalize()
        .map_err(|error| format!("配置文件不存在或无法访问：{error}"))?;
    if !candidate.is_file() {
        return Err("配置路径必须指向文件".into());
    }
    load(&candidate).map_err(|error| error.to_string())?;
    let mut path_guard = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
    let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
    if runtime.has_active() {
        return Err("切换配置文件前必须停止所有 Tunnel".into());
    }
    save_config_path(&app, &candidate)?;
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    state
        .auto_start_epoch
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    runtime.clear_inactive();
    *path_guard = candidate;
    drop(runtime);
    drop(path_guard);
    supervisor::clear_pending(&state);
    load_snapshot(&state)
}

#[tauri::command]
pub(crate) fn validate_config(
    path: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let config = match path {
        Some(path) if !path.trim().is_empty() => {
            let candidate = PathBuf::from(path.trim());
            if !candidate.exists() {
                return Err(format!("配置文件不存在：{}", candidate.display()));
            }
            load(&candidate).map_err(|error| error.to_string())?
        }
        _ => load_snapshot(&state)?.config,
    };
    validate(&config).map_err(|error| error.to_string())?;
    Ok("配置校验通过".into())
}

#[tauri::command]
pub(crate) fn save_settings(
    input: SettingsInput,
    state: State<'_, AppState>,
) -> Result<Settings, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let path = config_path(&state)?;
    let _guard = ConfigLock::acquire(&path).map_err(|error| error.to_string())?;
    let mut config = load(&path).map_err(|error| error.to_string())?;
    config.settings = Settings {
        host_key_policy: input.host_key_policy,
        connect_timeout_seconds: input.connect_timeout_seconds,
        server_alive_interval_seconds: input.server_alive_interval_seconds,
        server_alive_count_max: input.server_alive_count_max,
        tcp_keep_alive: input.tcp_keep_alive,
        compression: input.compression,
    };
    validate(&config).map_err(|error| error.to_string())?;
    ssh_forward_config::save(&path, &config).map_err(|error| error.to_string())?;
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(config.settings)
}

#[tauri::command]
pub(crate) fn create_host(input: HostInput, state: State<'_, AppState>) -> Result<Host, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let host = upsert_host(&config_path(&state)?, None, host_draft(input)?)
        .map_err(|error| error.to_string())?;
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(host)
}

#[tauri::command]
pub(crate) fn edit_host(
    original_name: String,
    input: HostInput,
    state: State<'_, AppState>,
) -> Result<Host, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let path = config_path(&state)?;
    ensure_host_editable(&state, &path, &original_name)?;
    let host = upsert_host(&path, Some(&original_name), host_draft(input)?)
        .map_err(|error| error.to_string())?;
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(host)
}

fn ensure_host_editable(state: &AppState, path: &Path, original_name: &str) -> Result<(), String> {
    let config = load(path).map_err(|error| error.to_string())?;
    let host = config
        .hosts
        .iter()
        .find(|host| host.name == original_name)
        .ok_or_else(|| format!("未找到服务器 '{original_name}'"))?;
    ensure_host_has_no_active_tunnels(state, &config, &host.id, "编辑")
}

pub(crate) fn ensure_host_has_no_active_tunnels(
    state: &AppState,
    config: &Config,
    host_id: &str,
    action: &str,
) -> Result<(), String> {
    let runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
    let mut names = config
        .tunnels
        .iter()
        .filter(|tunnel| {
            runtime.is_active(&tunnel.id)
                && (tunnel.host_id == host_id
                    || config.hosts.iter().any(|host| {
                        host.id == tunnel.host_id && host.jump_host_id.as_deref() == Some(host_id)
                    }))
        })
        .map(|tunnel| tunnel.name.as_str())
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Ok(());
    }
    names.sort_unstable();
    Err(format!(
        "请先停止该服务器关联的 Tunnel 再{action}：{}",
        names.join("、")
    ))
}

#[tauri::command]
pub(crate) fn delete_host(name: String, state: State<'_, AppState>) -> Result<(), String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let path = config_path(&state)?;
    let config = load(&path).map_err(|error| error.to_string())?;
    if let Some(host) = config.hosts.iter().find(|host| host.name == name) {
        ensure_host_has_no_active_tunnels(&state, &config, &host.id, "删除")?;
    }
    remove_host(&path, &name).map_err(|error| error.to_string())?;
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(())
}

#[tauri::command]
pub(crate) fn create_tunnel(
    input: TunnelInput,
    state: State<'_, AppState>,
) -> Result<Tunnel, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let tunnel = upsert_tunnel(&config_path(&state)?, None, tunnel_draft(input)?)
        .map_err(|error| error.to_string())?;
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(tunnel)
}

fn tunnel_by_name(state: &AppState, name: &str) -> Result<(PathBuf, Config, Tunnel), String> {
    let path = config_path(state)?;
    let config = load(&path).map_err(|error| error.to_string())?;
    let tunnel = config
        .tunnels
        .iter()
        .find(|item| item.name == name)
        .cloned()
        .ok_or("未找到 Tunnel")?;
    Ok((path, config, tunnel))
}

#[tauri::command]
pub(crate) fn edit_tunnel(
    original_name: String,
    input: TunnelInput,
    state: State<'_, AppState>,
) -> Result<Tunnel, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let (_, _, tunnel) = tunnel_by_name(&state, &original_name)?;
    if state
        .runtime
        .lock()
        .map_err(|_| "Tunnel 运行时锁不可用")?
        .is_active(&tunnel.id)
    {
        return Err("请先停止 Tunnel 再编辑".into());
    }
    let tunnel = upsert_tunnel(
        &config_path(&state)?,
        Some(&original_name),
        tunnel_draft(input)?,
    )
    .map_err(|error| error.to_string())?;
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(tunnel)
}

#[tauri::command]
pub(crate) async fn delete_tunnel(name: String, state: State<'_, AppState>) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state
            .config_operation
            .lock()
            .map_err(|_| "配置操作锁不可用")?;
        let (path, _, tunnel) = tunnel_by_name(&state, &name)?;
        stop_by_id(&state, &tunnel.id)?;
        remove_tunnel(&path, &name).map_err(|error| error.to_string())?;
        remove_tunnel_logs(&path, &tunnel.id);
        state
            .config_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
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
    expected_stop_epoch: Option<u64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state
            .config_operation
            .lock()
            .map_err(|_| "配置操作锁不可用")?;
        let (_, _, tunnel) = tunnel_by_name(&state, &name)?;
        let generation = state
            .config_generation
            .load(std::sync::atomic::Ordering::Acquire);
        drop(_operation);
        start_by_id(
            &state,
            &tunnel.id,
            StartSource::Manual,
            Some(generation),
            expected_stop_epoch,
        )
    })
    .await
    .unwrap_or_else(|_| Err("Tunnel 启动任务被取消".into()))
}

#[tauri::command]
pub(crate) async fn get_tunnel_diagnostics(
    name: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || diagnostics_for(&state, &name))
        .await
        .map_err(|error| format!("读取诊断日志失败：{error}"))?
}

fn diagnostics_for(state: &AppState, name: &str) -> Result<String, String> {
    let (path, _, tunnel) = tunnel_by_name(state, name)?;
    let missing = |p: &Path| format!("暂无诊断信息（日志文件 {} 不存在或为空）", p.display());
    if let Ok(runtime) = state.runtime.lock()
        && let Some(forward) = runtime.running(&tunnel.id)
    {
        let text = forward.diagnostics_text();
        if !text.is_empty() {
            return Ok(text);
        }
        if let Some(log_path) = forward.log_path() {
            return read_log_tail(log_path).ok_or_else(|| missing(log_path));
        }
    }
    let log_path = tunnel_log_path(&path, &tunnel.id);
    read_log_tail(&log_path).ok_or_else(|| missing(&log_path))
}

#[tauri::command]
pub(crate) fn open_tunnel_in_browser(
    name: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (_, _, tunnel) = tunnel_by_name(&state, &name)?;
    open_in_browser(&tunnel)
}

#[tauri::command]
pub(crate) async fn stop_tunnel(name: String, state: State<'_, AppState>) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (_, _, tunnel) = tunnel_by_name(&state, &name)?;
        stop_by_id(&state, &tunnel.id)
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

fn stop_by_id(state: &AppState, id: &str) -> Result<(), String> {
    let (stop_gen, mut forward) = state
        .runtime
        .lock()
        .map_err(|_| "Tunnel 运行时锁不可用")?
        .cancel(id);
    let result = forward
        .as_mut()
        .map_or(Ok(()), ForwardControl::stop_forward);
    if let Ok(mut runtime) = state.runtime.lock() {
        runtime.finish_stop(id, stop_gen, result.as_ref().err().cloned());
    }
    result
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
