use std::path::{Path, PathBuf};

use ssh_forward_config::{Config, ConfigLock, Host, Tunnel};

use crate::runtime::{AppState, ForwardControl};

pub(crate) fn with_locked_config<T>(
    state: &AppState,
    expected_path: Option<&str>,
    expected_generation: Option<u64>,
    mutate: impl FnOnce(&Path, &mut Config) -> Result<T, String>,
) -> Result<T, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    if let Some(expected) = expected_path
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && path.display().to_string() != expected
    {
        return Err("配置文件已切换，请刷新后重试".into());
    }
    let _guard = ConfigLock::acquire(&path).map_err(|error| error.to_string())?;
    let initial_bytes = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("读取配置文件失败：{error}")),
    };
    let (mut config, generation) = crate::snapshot::read_and_track_config(state, &path)?;
    if expected_generation.is_some_and(|expected| expected != generation) {
        return Err("配置已变更，请刷新后重试".into());
    }
    let value = mutate(&path, &mut config)?;
    let current_bytes = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("核对配置文件状态失败：{error}")),
    };
    if current_bytes != initial_bytes {
        return Err("配置文件在操作期间被外部修改或移走，已中止写入以保护外部变更".into());
    }
    let condition = match initial_bytes.as_deref() {
        Some(bytes) => ssh_forward_config::SaveCondition::MustMatchBytes(bytes),
        None => ssh_forward_config::SaveCondition::MustNotExist,
    };
    ssh_forward_config::save_with_condition(&path, &config, condition)
        .map_err(|error| error.to_string())?;
    state
        .config_seen_on_disk
        .store(true, std::sync::atomic::Ordering::Release);
    if let Ok(mut cached) = state.last_known_config.lock() {
        *cached = Some(config);
    }
    state
        .config_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(value)
}

pub(crate) fn find_host<'a>(
    config: &'a Config,
    id: Option<&str>,
    name: &str,
) -> Result<&'a Host, String> {
    match id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(hid) => config
            .hosts
            .iter()
            .find(|item| item.id == hid)
            .ok_or_else(|| format!("未找到目标服务器 (id={hid})，配置可能已变更")),
        None => config
            .hosts
            .iter()
            .find(|item| item.name == name)
            .ok_or_else(|| format!("未找到服务器 '{name}'")),
    }
}

pub(crate) fn find_tunnel<'a>(
    config: &'a Config,
    id: Option<&str>,
    name: &str,
) -> Result<&'a Tunnel, String> {
    match id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(tid) => config
            .tunnels
            .iter()
            .find(|item| item.id == tid)
            .ok_or_else(|| format!("未找到目标 Tunnel (id={tid})，配置可能已变更")),
        None => config
            .tunnels
            .iter()
            .find(|item| item.name == name)
            .ok_or_else(|| format!("未找到 Tunnel '{name}'")),
    }
}

pub(crate) fn ensure_host_has_no_active_tunnels(
    state: &AppState,
    config: &Config,
    host_id: &str,
    action: &str,
) -> Result<(), String> {
    let runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
    let mut names: Vec<String> = config
        .tunnels
        .iter()
        .filter(|tunnel| {
            runtime.is_active(&tunnel.id)
                && (tunnel.host_id == host_id
                    || config.hosts.iter().any(|host| {
                        host.id == tunnel.host_id && host.jump_host_id.as_deref() == Some(host_id)
                    }))
        })
        .map(|tunnel| tunnel.name.clone())
        .collect();
    for (id, meta) in runtime.active_entries() {
        if meta.host_id == host_id
            || meta
                .jump_hop
                .as_ref()
                .is_some_and(|jump| jump.id == host_id)
        {
            if let Some(tunnel) = config.tunnels.iter().find(|tunnel| tunnel.id == id) {
                names.push(tunnel.name.clone());
            } else {
                names.push(format!("{} (已移除实例)", meta.name));
            }
        }
    }
    if names.is_empty() {
        return Ok(());
    }
    names.sort_unstable();
    names.dedup();
    Err(format!(
        "请先停止该服务器关联的 Tunnel 再{action}：{}",
        names.join("、")
    ))
}

pub(crate) fn tunnel_by_name(
    state: &AppState,
    name: &str,
) -> Result<(PathBuf, Config, Tunnel), String> {
    let (path, config, _) = crate::snapshot::load_active_config(state)?;
    let tunnel = config
        .tunnels
        .iter()
        .find(|item| item.name == name)
        .cloned()
        .ok_or("未找到 Tunnel")?;
    Ok((path, config, tunnel))
}

pub(crate) fn stop_by_id(
    state: &AppState,
    id: &str,
    instance_id: Option<u64>,
) -> Result<(), String> {
    let (stop_gen, mut forward, signal) = state
        .runtime
        .lock()
        .map_err(|_| "Tunnel 运行时锁不可用")?
        .cancel_instance(id, instance_id)?;
    if let Some(signal) = signal {
        return if crate::runtime::wait_stop_signal(&signal, std::time::Duration::from_secs(5)) {
            Ok(())
        } else {
            Err("等待巡检归还隧道句柄超时，请重试停止".into())
        };
    }
    let result = forward
        .as_mut()
        .map_or(Ok(()), ForwardControl::stop_forward);
    if let Ok(mut runtime) = state.runtime.lock() {
        runtime.finish_stop(id, stop_gen, result.as_ref().err().cloned());
    }
    result
}
