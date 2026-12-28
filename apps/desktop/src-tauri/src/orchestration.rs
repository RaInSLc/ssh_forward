use std::{path::Path, sync::atomic::Ordering, time::Instant};

use ssh_forward_config::{Config, Tunnel};
use ssh_forward_core::{RuntimePaths, resolve_jump_host, start_monitored_tunnel as start_core};
use ssh_forward_ssh::OpenSshForward;

use crate::{
    platform::open_in_browser,
    runtime::{ActiveTunnelMeta, AppState, ForwardControl, StartTicket, wait_until_ready},
    snapshot::load_active_config_snapshot,
    trust::KnownHostsStage,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartSource {
    Manual,
    AutoStart,
    Reconnect { generation: u64, initial_auto: bool },
}

impl StartSource {
    pub(crate) fn needs_auto_start(self) -> bool {
        matches!(
            self,
            Self::AutoStart
                | Self::Reconnect {
                    initial_auto: true,
                    ..
                }
        )
    }
}

/// The authorization is immutable across dispatch, file I/O and both SSH handshakes.
#[derive(Clone)]
pub(crate) struct PendingStart {
    pub(crate) id: String,
    pub(crate) source: StartSource,
    pub(crate) generation: u64,
    pub(crate) epoch: u64,
    pub(crate) stop_epoch: u64,
    pub(crate) meta: ActiveTunnelMeta,
}

impl PendingStart {
    pub(crate) fn same_request(&self, other: &Self) -> bool {
        self.id == other.id
            && self.source == other.source
            && self.epoch == other.epoch
            && self.stop_epoch == other.stop_epoch
    }

    pub(crate) fn is_current(&self, state: &AppState) -> bool {
        !state.shutdown.load(Ordering::Acquire)
            && self.stop_epoch == state.stop_epoch.load(Ordering::Acquire)
            && self.epoch == state.auto_start_epoch.load(Ordering::Acquire)
            && (!self.source.needs_auto_start()
                || self.epoch != state.auto_start_cancelled_epoch.load(Ordering::Acquire))
    }

    pub(crate) fn authorize<'a>(
        &self,
        config: &'a Config,
        generation: u64,
        epoch: u64,
    ) -> Result<&'a Tunnel, String> {
        if epoch != self.epoch
            || (self.source == StartSource::Manual && generation != self.generation)
        {
            return Err("配置已变更，请刷新后重试".into());
        }
        let tunnel = config
            .tunnels
            .iter()
            .find(|item| item.id == self.id)
            .ok_or("未找到 Tunnel，配置可能已被移除")?;
        if !source_is_eligible(config, tunnel, self.source) {
            return Err(if !tunnel.enabled {
                "Tunnel 已禁用"
            } else if self.source.needs_auto_start() && !tunnel.auto_start {
                "已取消自动启动"
            } else if matches!(self.source, StartSource::Reconnect { .. }) && !tunnel.auto_reconnect
            {
                "已关闭自动重连"
            } else {
                "Tunnel 所属服务器已禁用"
            }
            .into());
        }
        if !self.meta.same_route_in_config(tunnel, config) {
            return Err(
                if self.meta.host_key_policy != config.settings.host_key_policy {
                    "主机指纹校验策略已变化，须重新确认"
                } else {
                    "目标、端口、认证或连接参数已变化，须重新确认"
                }
                .into(),
            );
        }
        Ok(tunnel)
    }
}

fn source_is_eligible(config: &Config, tunnel: &Tunnel, source: StartSource) -> bool {
    tunnel.enabled
        && config
            .hosts
            .iter()
            .any(|host| host.id == tunnel.host_id && host.enabled)
        && (!source.needs_auto_start() || tunnel.auto_start)
        && (!matches!(source, StartSource::Reconnect { .. }) || tunnel.auto_reconnect)
}

pub(crate) fn start_by_id_verified(state: &AppState, request: PendingStart) -> Result<(), String> {
    if !request.is_current(state) {
        return Err("Tunnel 启动已取消".into());
    }
    // Reading can take seconds on a share. A switch may complete before we claim the ticket.
    let observed = load_active_config_snapshot(state);
    let operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    if !request.is_current(state) {
        return Err("启动请求所属的配置已切换或已停止".into());
    }
    let id = &request.id;
    let source = request.source;
    let path_guard = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
    let checked = observed.and_then(|snapshot| {
        let (path, config, generation, epoch) =
            if snapshot.2 != state.config_generation.load(Ordering::Acquire) {
                let config = state
                    .last_known_config
                    .lock()
                    .map_err(|_| "配置缓存不可用")?
                    .clone()
                    .ok_or("配置缓存尚未就绪")?;
                (
                    path_guard.clone(),
                    config,
                    state.config_generation.load(Ordering::Acquire),
                    state.auto_start_epoch.load(Ordering::Acquire),
                )
            } else {
                snapshot
            };
        let tunnel = request.authorize(&config, generation, epoch)?.clone();
        Ok((path, config, tunnel))
    });
    let (path, config, tunnel, ticket, live) = {
        let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
        let (path, config, tunnel) = checked.inspect_err(|reason: &String| {
            runtime.reject_pending(id, source, reason.clone());
        })?;
        let ticket = runtime
            .claim(id, source)
            .ok_or("该启动请求已失效或 Tunnel 已在处理中")?;
        runtime.set_meta(
            id,
            ActiveTunnelMeta::from_tunnel_in_config(&tunnel, &config),
        );
        let live = runtime
            .watch_handshake(&ticket, &request)
            .ok_or("握手已失效")?;
        (path, config, tunnel, ticket, live)
    };
    drop(path_guard);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut guard = live.lock().map_err(|_| "SSH 握手状态不可用")?;
        let (forward, stage, timeout) = launch(&path, &config, &tunnel, &ticket)?;
        *guard = Some(forward);
        drop(guard);
        drop(operation);
        wait_until_ready(&live, &tunnel, timeout, &ticket)?;
        Ok((live, stage))
    }))
    .unwrap_or_else(|_| Err("Tunnel 启动线程异常退出".into()));
    finish_start(state, &request, &ticket, result)
}

fn launch(
    path: &Path,
    config: &Config,
    tunnel: &Tunnel,
    ticket: &StartTicket,
) -> Result<(OpenSshForward, KnownHostsStage, u16), String> {
    let host = config
        .hosts
        .iter()
        .find(|host| host.id == tunnel.host_id)
        .ok_or("未找到 Tunnel 对应的服务器")?;
    let via_jump = resolve_jump_host(config, host)
        .map_err(|e| e.to_string())?
        .is_some();
    let paths = RuntimePaths::for_tunnel(path, &tunnel.id);
    let stage = KnownHostsStage::prepare(paths.known_hosts(), config.settings.host_key_policy)?;
    let mut options = paths.options();
    options.known_hosts = Some(stage.path());
    if ticket.cancelled() {
        return Err("Tunnel 启动已取消".into());
    }
    let forward = start_core(config, &tunnel.name, options).map_err(|error| error.to_string())?;
    let timeout = config
        .settings
        .connect_timeout_seconds
        .saturating_mul(if via_jump { 2 } else { 1 });
    Ok((forward, stage, timeout))
}

type LiveHandshake = std::sync::Arc<std::sync::Mutex<Option<OpenSshForward>>>;

fn finish_start(
    state: &AppState,
    request: &PendingStart,
    ticket: &StartTicket,
    result: Result<(LiveHandshake, KnownHostsStage), String>,
) -> Result<(), String> {
    let id = &request.id;
    let operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    if ticket.cancelled() || !request.is_current(state) {
        state
            .runtime
            .lock()
            .map_err(|_| "Tunnel 运行时锁不可用")?
            .cancel_start(id, ticket);
        return Err("Tunnel 启动已取消".into());
    }
    // Re-read even if the supervisor has not yet noticed an edit. Failures need the
    // same checks as successes to prevent an ineligible first start from turning into a retry.
    let checked = load_active_config_snapshot(state).and_then(|(_, config, generation, epoch)| {
        request.authorize(&config, generation, epoch).cloned()
    });
    let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
    if !runtime.owns_start(id, ticket) || !request.is_current(state) {
        runtime.cancel_start(id, ticket);
        return Err("Tunnel 启动已取消".into());
    }
    let tunnel = checked.inspect_err(|error| runtime.reject_ticket(id, ticket, error.clone()))?;
    let (live, stage) = result.inspect_err(|error| {
        runtime.fail_start(
            id,
            ticket,
            error.clone(),
            tunnel.auto_reconnect,
            Instant::now(),
        );
    })?;
    let mut forward = live
        .lock()
        .map_err(|_| "SSH 握手状态不可用")?
        .take()
        .ok_or("Tunnel 启动已取消")?;
    if !matches!(forward.running(), Ok(true)) {
        let reason = "OpenSSH 在提交连接前已退出".to_owned();
        runtime.fail_start(
            id,
            ticket,
            reason.clone(),
            tunnel.auto_reconnect,
            Instant::now(),
        );
        return Err(reason);
    }
    let records = stage
        .commit_for(&request.meta)
        .inspect_err(|reason| runtime.reject_ticket(id, ticket, reason.clone()))?;
    runtime.set_records(id, ticket, records);
    let open = runtime
        .commit_start(id, ticket, forward, Instant::now())
        .map_err(|_| "Tunnel 启动已取消")?;
    drop(runtime);
    drop(operation);
    if open && tunnel.auto_open_browser {
        let _ = open_verified(state, tunnel, Some(ticket.generation));
    }
    Ok(())
}

pub(crate) fn open_verified(
    state: &AppState,
    mut tunnel: Tunnel,
    instance_id: Option<u64>,
) -> Result<(), String> {
    let mut runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
    let meta = runtime
        .meta(&tunnel.id)
        .ok_or("运行实例已变更或已停止，请刷新后重试")?;
    tunnel.kind = meta.kind;
    tunnel.local.host.clone_from(&meta.local_host);
    tunnel.local.port = meta.local_port;
    tunnel.browser_path.clone_from(&meta.browser_path);
    let forward = runtime
        .running_mut(&tunnel.id, instance_id)
        .ok_or("运行实例已变更、停止或正在巡检，请刷新后重试")?;
    if tunnel.kind != ssh_forward_config::TunnelType::Local {
        return Err("仅本地端口转发支持用浏览器打开".into());
    }
    if forward.process_id().is_none()
        || !forward.running()?
        || !crate::runtime_support::verify_local_listening(forward, &tunnel)?
        || !forward.running()?
    {
        return Err("无法确认运行实例与本机监听归属，已取消打开".into());
    }
    open_in_browser(&tunnel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_forward_config::{Auth, Endpoint, Host, TunnelType};

    fn enabled_config() -> (Config, Tunnel) {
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
        let tunnel = Tunnel {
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
        (config, tunnel)
    }

    #[test]
    fn in_flight_changes_close_the_owned_process_before_the_worker_returns() {
        use crate::runtime::RuntimeStore;
        for change in ["off", "host", "policy", "invalid", "stop", "rename"] {
            let (mut config, tunnel) = enabled_config();
            config.tunnels.push(tunnel.clone());
            let request = PendingStart {
                id: tunnel.id.clone(),
                source: StartSource::AutoStart,
                epoch: 1,
                generation: 1,
                stop_epoch: 0,
                meta: ActiveTunnelMeta::from_tunnel_in_config(&tunnel, &config),
            };
            let id = &tunnel.id;
            let mut store = RuntimeStore::<usize>::new();
            assert!(store.reserve_auto(id));
            let ticket = store.claim(id, request.source).unwrap();
            let live = store.watch_handshake(&ticket, &request).unwrap();
            *live.lock().unwrap() = Some(42);
            match change {
                "off" => config.tunnels[0].auto_start = false,
                "host" => config.hosts[0].enabled = false,
                "policy" => {
                    config.settings.host_key_policy = ssh_forward_config::HostKeyPolicy::Strict
                }
                "rename" => config.tunnels[0].name = "renamed".into(),
                "stop" => {
                    store.cancel(id);
                }
                _ => (),
            }
            let read = if change == "invalid" {
                Err("配置无效")
            } else {
                Ok(&config)
            };
            store.revoke_stale_starts(read, 2, 1);
            assert_eq!(ticket.cancelled(), change != "rename", "{change}");
            assert_eq!(
                live.lock().unwrap().is_some(),
                change == "rename",
                "{change}"
            );
        }
    }

    #[test]
    fn automatic_sources_recheck_current_flags_and_host_state() {
        let (mut config, mut tunnel) = enabled_config();
        assert!(source_is_eligible(&config, &tunnel, StartSource::AutoStart));
        let retry = StartSource::Reconnect {
            generation: 9,
            initial_auto: false,
        };
        let initial = StartSource::Reconnect {
            generation: 9,
            initial_auto: true,
        };
        assert!(source_is_eligible(&config, &tunnel, retry));
        tunnel.auto_start = false;
        assert!(source_is_eligible(&config, &tunnel, retry));
        assert!(!source_is_eligible(&config, &tunnel, initial));
        tunnel.auto_start = true;
        tunnel.auto_reconnect = false;
        assert!(!source_is_eligible(&config, &tunnel, retry));
        config.hosts[0].enabled = false;
        assert!(!source_is_eligible(
            &config,
            &tunnel,
            StartSource::AutoStart
        ));
        assert!(!source_is_eligible(&config, &tunnel, StartSource::Manual));
    }
}
