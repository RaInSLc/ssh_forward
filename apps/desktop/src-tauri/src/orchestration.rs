use std::{path::Path, time::Instant};

use ssh_forward_config::{Config, Tunnel, load};
use ssh_forward_core::{RuntimePaths, resolve_jump_host, start_tunnel as start_core};

use crate::{
    platform::open_in_browser,
    runtime::{ActiveTunnelMeta, AppState, ForwardControl, StartTicket, wait_until_ready},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartSource {
    Manual,
    AutoStart,
    Reconnect,
}

pub(crate) fn start_by_id(
    state: &AppState,
    tunnel_id: &str,
    source: StartSource,
    expected_generation: Option<u64>,
    expected_stop_epoch: Option<u64>,
) -> Result<(), String> {
    start_by_id_verified(
        state,
        tunnel_id,
        source,
        expected_generation,
        expected_stop_epoch,
        None,
    )
}

pub(crate) fn start_by_id_verified(
    state: &AppState,
    tunnel_id: &str,
    source: StartSource,
    expected_generation: Option<u64>,
    expected_stop_epoch: Option<u64>,
    expected_meta: Option<&ActiveTunnelMeta>,
) -> Result<(), String> {
    if state.shutdown.load(std::sync::atomic::Ordering::Acquire) {
        return Err("应用正在退出".into());
    }
    let stop_epoch = state.stop_epoch.load(std::sync::atomic::Ordering::Acquire);
    if expected_stop_epoch.is_some_and(|expected| expected != stop_epoch) {
        return stop_cancelled(source);
    }
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = load(&path).map_err(|error| error.to_string())?;
    if stop_epoch_changed(state, stop_epoch) {
        return stop_cancelled(source);
    }
    if generation_changed(state, expected_generation) {
        requeue_stale_source(state, tunnel_id, source);
        return stale_generation(source);
    }
    let tunnel = config
        .tunnels
        .iter()
        .find(|item| item.id == tunnel_id)
        .cloned()
        .ok_or("未找到 Tunnel")?;
    if let Some(expected) = expected_meta
        && !expected.same_route_in_config(&tunnel, &config)
    {
        if source != StartSource::Manual
            && let Ok(mut runtime) = state.runtime.lock()
        {
            runtime.set_desired(tunnel_id, false);
        }
        return Err("配置已变更，请刷新后重试".into());
    }
    if source == StartSource::Manual {
        if !tunnel.enabled {
            return Err("Tunnel 已禁用".into());
        }
        let host = config
            .hosts
            .iter()
            .find(|host| host.id == tunnel.host_id)
            .ok_or("未找到 Tunnel 对应的服务器")?;
        if !host.enabled {
            return Err("Tunnel 所属服务器已禁用".into());
        }
    }
    if !source_is_eligible(&config, &tunnel, source) {
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.set_desired(tunnel_id, false);
        }
        return Ok(());
    }
    let mut stale_before_ticket = false;
    let mut route_changed_on_reconnect = false;
    let start = {
        let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
        if generation_changed(state, expected_generation) || stop_epoch_changed(state, stop_epoch) {
            stale_before_ticket = true;
            None
        } else if source == StartSource::Reconnect
            && let Some(prev_meta) = runtime.meta(tunnel_id)
            && !prev_meta.same_route_in_config(&tunnel, &config)
        {
            route_changed_on_reconnect = true;
            None
        } else {
            let ticket = runtime.begin_start(
                tunnel_id,
                source == StartSource::Manual,
                source != StartSource::Reconnect,
            );
            if ticket.is_some() {
                runtime.set_meta(
                    tunnel_id,
                    crate::runtime::ActiveTunnelMeta::from_tunnel_in_config(&tunnel, &config),
                );
            }
            ticket
        }
    };
    if route_changed_on_reconnect {
        if let Ok(mut runtime) = state.runtime.lock()
            && let Some(ticket) = runtime.begin_start(tunnel_id, false, false)
        {
            runtime.fail_start(
                tunnel_id,
                &ticket,
                "配置目标或端口已变更，已暂停自动重连；请确认后手动重启".into(),
                false,
                Instant::now(),
            );
        }
        return Ok(());
    }
    if stale_before_ticket {
        if stop_epoch_changed(state, stop_epoch) {
            return stop_cancelled(source);
        }
        if generation_changed(state, expected_generation) {
            requeue_stale_source(state, tunnel_id, source);
            return stale_generation(source);
        }
        return Ok(());
    }
    let ticket = match start {
        Some(ticket) => ticket,
        None => {
            return if source == StartSource::Manual {
                Err("Tunnel 已在运行或正在处理中".into())
            } else {
                Ok(())
            };
        }
    };
    if stop_epoch_changed(state, stop_epoch) {
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.cancel_start(tunnel_id, &ticket);
        }
        return stop_cancelled(source);
    }
    if generation_changed(state, expected_generation) {
        release_stale_start(state, tunnel_id, source, &ticket);
        return stale_generation(source);
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        build_ready_forward(&path, &config, &tunnel, &ticket)
    }))
    .unwrap_or_else(|_| Err("Tunnel 启动线程异常退出".into()));
    match result {
        Ok(mut forward) => {
            if generation_changed(state, expected_generation)
                || stop_epoch_changed(state, stop_epoch)
            {
                if stop_epoch_changed(state, stop_epoch) {
                    if let Ok(mut runtime) = state.runtime.lock() {
                        runtime.cancel_start(tunnel_id, &ticket);
                    }
                    let _ = forward.stop_forward();
                    return stop_cancelled(source);
                }
                release_stale_start(state, tunnel_id, source, &ticket);
                let _ = forward.stop_forward();
                return stale_generation(source);
            }
            let commit = state
                .runtime
                .lock()
                .map_err(|_| "Tunnel 运行时锁不可用")?
                .commit_start(tunnel_id, &ticket, forward, std::time::Instant::now());
            let open_browser = match commit {
                Ok(open_browser) => open_browser,
                Err(mut cancelled) => {
                    let _ = cancelled.stop_forward();
                    return if stop_epoch_changed(state, stop_epoch) {
                        stop_cancelled(source)
                    } else {
                        Ok(())
                    };
                }
            };
            if tunnel.auto_open_browser && open_browser {
                let _ = open_in_browser(&tunnel);
            }
            Ok(())
        }
        Err(error) => {
            if stop_epoch_changed(state, stop_epoch) {
                if let Ok(mut runtime) = state.runtime.lock() {
                    runtime.cancel_start(tunnel_id, &ticket);
                }
                return stop_cancelled(source);
            }
            if generation_changed(state, expected_generation) {
                release_stale_start(state, tunnel_id, source, &ticket);
                return stale_generation(source);
            }
            if let Ok(mut runtime) = state.runtime.lock() {
                runtime.fail_start(
                    tunnel_id,
                    &ticket,
                    error.clone(),
                    tunnel.auto_reconnect,
                    Instant::now(),
                );
            }
            Err(error)
        }
    }
}

fn stale_generation(source: StartSource) -> Result<(), String> {
    if source == StartSource::Manual {
        Err("配置已变更，请重试".into())
    } else {
        Ok(())
    }
}

fn requeue_stale_source(state: &AppState, tunnel_id: &str, source: StartSource) {
    if source != StartSource::Manual {
        crate::supervisor::requeue_for_current_generation(state, tunnel_id.to_owned(), source);
    }
}

fn release_stale_start(
    state: &AppState,
    tunnel_id: &str,
    source: StartSource,
    ticket: &StartTicket,
) {
    if source == StartSource::Manual {
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.cancel_start(tunnel_id, ticket);
        }
        return;
    }
    if let Ok(mut runtime) = state.runtime.lock() {
        runtime.requeue_start(tunnel_id, ticket);
    }
    crate::supervisor::requeue_for_current_generation(state, tunnel_id.to_owned(), source);
}

fn generation_changed(state: &AppState, expected: Option<u64>) -> bool {
    !generation_matches(
        state
            .config_generation
            .load(std::sync::atomic::Ordering::Acquire),
        expected,
    )
}

fn stop_epoch_changed(state: &AppState, expected: u64) -> bool {
    state.stop_epoch.load(std::sync::atomic::Ordering::Acquire) != expected
}

fn stop_cancelled(source: StartSource) -> Result<(), String> {
    if source == StartSource::Manual {
        Err("Tunnel 启动已取消".into())
    } else {
        Ok(())
    }
}

fn generation_matches(current: u64, expected: Option<u64>) -> bool {
    expected.is_none_or(|generation| generation == current)
}

fn source_is_eligible(config: &Config, tunnel: &Tunnel, source: StartSource) -> bool {
    if source == StartSource::Manual {
        return true;
    }
    let host_enabled = config
        .hosts
        .iter()
        .any(|host| host.id == tunnel.host_id && host.enabled);
    tunnel.enabled
        && host_enabled
        && match source {
            StartSource::AutoStart => tunnel.auto_start,
            StartSource::Reconnect => tunnel.auto_reconnect,
            StartSource::Manual => true,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_forward_config::{Auth, Endpoint, Host, TunnelType};

    #[test]
    fn automatic_sources_recheck_current_flags_and_host_state() {
        let mut config = Config::default();
        config.hosts.push(Host {
            id: "host".into(),
            name: "host".into(),
            hostname: "example.test".into(),
            port: 22,
            username: "user".into(),
            auth: Auth::default(),
            jump_host_id: None,
            proxy_command: None,
            identities_only: None,
            certificate_file: None,
            compression: None,
            custom_options: vec![],
            enabled: true,
        });
        let mut tunnel = Tunnel {
            id: "id".into(),
            name: "test".into(),
            host_id: "host".into(),
            kind: TunnelType::Local,
            local: Endpoint::localhost(8080),
            remote: Some(Endpoint::localhost(80)),
            gateway_ports: false,
            custom_options: vec![],
            auto_start: true,
            auto_reconnect: true,
            auto_open_browser: false,
            browser_path: None,
            enabled: true,
        };
        assert!(source_is_eligible(&config, &tunnel, StartSource::AutoStart));
        assert!(source_is_eligible(&config, &tunnel, StartSource::Reconnect));
        tunnel.auto_reconnect = false;
        assert!(!source_is_eligible(
            &config,
            &tunnel,
            StartSource::Reconnect
        ));
        config.hosts[0].enabled = false;
        assert!(!source_is_eligible(
            &config,
            &tunnel,
            StartSource::AutoStart
        ));
        assert!(source_is_eligible(&config, &tunnel, StartSource::Manual));
        assert!(generation_matches(2, None));
        assert!(generation_matches(2, Some(2)));
        assert!(!generation_matches(2, Some(1)));
    }
}

fn build_ready_forward(
    path: &Path,
    config: &Config,
    tunnel: &Tunnel,
    ticket: &StartTicket,
) -> Result<ssh_forward_ssh::OpenSshForward, String> {
    if ticket.cancelled() {
        return Err("Tunnel 启动已取消".into());
    }
    let host = config
        .hosts
        .iter()
        .find(|host| host.id == tunnel.host_id)
        .ok_or("未找到 Tunnel 对应的服务器")?;
    let hop_count = if resolve_jump_host(config, host)
        .map_err(|error| error.to_string())?
        .is_some()
    {
        2
    } else {
        1
    };
    let paths = RuntimePaths::for_tunnel(path, &tunnel.id);
    let mut forward =
        start_core(config, &tunnel.name, paths.options()).map_err(|error| error.to_string())?;
    if let Err(error) = wait_until_ready(
        &mut forward,
        tunnel,
        config
            .settings
            .connect_timeout_seconds
            .saturating_mul(hop_count),
        ticket,
    ) {
        let _ = forward.stop();
        return Err(error);
    }
    Ok(forward)
}
