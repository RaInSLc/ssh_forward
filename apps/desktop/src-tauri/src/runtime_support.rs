use std::{
    collections::{HashMap, VecDeque},
    io,
    net::{TcpListener, ToSocketAddrs},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) type StopSignal = Arc<(Mutex<bool>, Condvar)>;
pub(crate) type PendingStart = (String, crate::orchestration::StartSource, u64, u64);

pub(crate) fn new_stop_signal() -> StopSignal {
    Arc::new((Mutex::new(false), Condvar::new()))
}

pub(crate) fn notify_stop_signal(signal: &StopSignal) {
    if let Ok(mut done) = signal.0.lock() {
        *done = true;
        signal.1.notify_all();
    }
}

pub(crate) fn wait_stop_signal(signal: &StopSignal, timeout: Duration) -> bool {
    let Ok(mut done) = signal.0.lock() else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    while !*done {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        let Ok((guard, _)) = signal.1.wait_timeout(done, remaining) else {
            return false;
        };
        done = guard;
    }
    true
}

use serde::Serialize;
use ssh_forward_config::{Config, Tunnel, TunnelType};
use ssh_forward_ssh::OpenSshForward;

use crate::runtime::RuntimeStore;

pub(crate) struct StartTicket {
    pub(crate) generation: u64,
    pub(crate) cancelled: Arc<AtomicBool>,
}

impl StartTicket {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) config_path: Arc<Mutex<PathBuf>>,
    pub(crate) config_operation: Arc<Mutex<()>>,
    pub(crate) runtime: Arc<Mutex<RuntimeStore<OpenSshForward>>>,
    pub(crate) shutdown: Arc<AtomicBool>,
    pub(crate) supervisor: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
    pub(crate) start_workers: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    pub(crate) pending_starts: Arc<Mutex<VecDeque<PendingStart>>>,
    pub(crate) config_generation: Arc<AtomicU64>,
    pub(crate) auto_start_epoch: Arc<AtomicU64>,
    /// 记录已被“停止全部”撤销自动启动资格的 auto_start_epoch，防止配置恢复后自动复活。
    pub(crate) auto_start_cancelled_epoch: Arc<AtomicU64>,
    /// 每次“停止全部”递增，阻止已经开始但尚未提交的启动跨越停止操作。
    pub(crate) stop_epoch: Arc<AtomicU64>,
    pub(crate) supervisor_health: Arc<Mutex<SupervisorHealth>>,
    /// 最近一次成功读取的配置缓存（不含运行态），用于配置盘暂时损坏或消失时按 ID/名称停止活动隧道。
    pub(crate) last_known_config: Arc<Mutex<Option<Config>>>,
    /// 当前路径是否已在磁盘上存在过，避免既有文件移走后静默退化为空配置。
    pub(crate) config_seen_on_disk: Arc<AtomicBool>,
    pub(crate) tray_ready: Arc<AtomicBool>,
}

/// 隧道启动时记录的非敏感元数据摘要，用于配置漂移对比与外部删除后保持管理可见。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveTunnelMeta {
    pub(crate) name: String,
    pub(crate) host_id: String,
    pub(crate) kind: TunnelType,
    pub(crate) local_host: String,
    pub(crate) local_port: u16,
    pub(crate) remote_host: Option<String>,
    pub(crate) remote_port: Option<u16>,
}

impl ActiveTunnelMeta {
    pub(crate) fn from_tunnel(tunnel: &Tunnel) -> Self {
        Self {
            name: tunnel.name.clone(),
            host_id: tunnel.host_id.clone(),
            kind: tunnel.kind,
            local_host: tunnel.local.host.clone(),
            local_port: tunnel.local.port,
            remote_host: tunnel.remote.as_ref().map(|item| item.host.clone()),
            remote_port: tunnel.remote.as_ref().map(|item| item.port),
        }
    }

    pub(crate) fn same_route(&self, tunnel: &Tunnel) -> bool {
        self.host_id == tunnel.host_id
            && self.kind == tunnel.kind
            && self.local_host == tunnel.local.host
            && self.local_port == tunnel.local.port
            && self.remote_host.as_deref() == tunnel.remote.as_ref().map(|item| item.host.as_str())
            && self.remote_port == tunnel.remote.as_ref().map(|item| item.port)
    }
}

#[derive(Clone, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SupervisorHealth {
    pub(crate) state: String,
    pub(crate) message: Option<String>,
}

#[derive(Clone, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelStatus {
    pub(crate) state: String,
    pub(crate) message: Option<String>,
    /// 统一异常弹窗分类：仅 reconnecting / paused 状态携带。
    pub(crate) alert_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reconnect_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) config_drift: Option<String>,
}

pub(crate) trait ForwardControl {
    fn running(&mut self) -> Result<bool, String>;
    fn stop_forward(&mut self) -> Result<(), String>;
    fn exit_stderr_tail(&mut self) -> Vec<String>;
    fn process_id(&self) -> Option<u32> {
        None
    }
    fn local_forward_confirmed(&self) -> bool {
        true
    }
    fn local_listening_ips(&self) -> Vec<std::net::IpAddr> {
        Vec::new()
    }
    fn local_bind_error(&self) -> Option<String> {
        None
    }
    fn remote_forward_confirmed(&self) -> bool;
    fn channel_warning(&self) -> Option<String> {
        None
    }
}

impl ForwardControl for OpenSshForward {
    fn running(&mut self) -> Result<bool, String> {
        self.is_running().map_err(|error| error.to_string())
    }
    fn stop_forward(&mut self) -> Result<(), String> {
        self.stop().map_err(|error| error.to_string())
    }
    fn exit_stderr_tail(&mut self) -> Vec<String> {
        self.exit_stderr_tail()
    }
    fn process_id(&self) -> Option<u32> {
        Some(self.id())
    }
    fn local_forward_confirmed(&self) -> bool {
        OpenSshForward::local_forward_confirmed(self)
    }
    fn local_listening_ips(&self) -> Vec<std::net::IpAddr> {
        OpenSshForward::local_listening_ips(self)
    }
    fn local_bind_error(&self) -> Option<String> {
        OpenSshForward::local_bind_error(self)
    }
    fn remote_forward_confirmed(&self) -> bool {
        OpenSshForward::remote_forward_confirmed(self)
    }
    fn channel_warning(&self) -> Option<String> {
        self.recent_channel_warning()
    }
}

const READY_POLL: Duration = Duration::from_millis(40);
const READY_TIMEOUT_MAX: Duration = Duration::from_secs(30);

pub(crate) fn describe_exit(config: &Config, tunnel_id: &str, stderr: &[String]) -> String {
    if !stderr.is_empty() {
        return format!(
            "OpenSSH 已退出，原始输出：\n{}",
            stderr
                .iter()
                .rev()
                .take(8)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    config
        .tunnels
        .iter()
        .find(|tunnel| tunnel.id == tunnel_id)
        .and_then(|tunnel| config.hosts.iter().find(|host| host.id == tunnel.host_id))
        .map(|host| match host.auth.kind {
            ssh_forward_config::AuthType::SshAgent => {
                "OpenSSH 进程已退出：请检查 SSH Agent、密钥及网络连接"
            }
            ssh_forward_config::AuthType::Password => {
                "OpenSSH 进程已退出：请检查密码、用户名、端口及网络连接"
            }
            ssh_forward_config::AuthType::PrivateKey => {
                "OpenSSH 进程已退出：请检查私钥路径、格式、权限及网络连接"
            }
        })
        .unwrap_or("OpenSSH 进程已退出；请检查认证、Host Key 或网络连接")
        .into()
}

pub(crate) fn wait_until_ready<F: ForwardControl>(
    forward: &mut F,
    tunnel: &Tunnel,
    connect_timeout_seconds: u16,
    ticket: &StartTicket,
) -> Result<(), String> {
    let timeout = Duration::from_secs(u64::from(connect_timeout_seconds).saturating_add(2))
        .min(READY_TIMEOUT_MAX);
    let deadline = Instant::now() + timeout;
    loop {
        if ticket.cancelled() {
            return Err("Tunnel 启动已取消".into());
        }
        if !forward.running()? {
            return Err(describe_ready_exit(&forward.exit_stderr_tail()));
        }
        match tunnel.kind {
            TunnelType::Remote => {
                if forward.remote_forward_confirmed() {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err("OpenSSH 未在就绪窗口内收到远端端口绑定确认".into());
                }
            }
            _ => {
                if let Some(bind_error) = forward.local_bind_error() {
                    return Err(bind_error);
                }
                if forward.local_forward_confirmed() && verify_local_listening(forward, tunnel)? {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "OpenSSH 未在就绪窗口内确认监听 {}:{}",
                        tunnel.local.host, tunnel.local.port
                    ));
                }
            }
        }
        thread::sleep(READY_POLL);
    }
}

pub(crate) fn verify_local_listening<F: ForwardControl>(
    forward: &F,
    tunnel: &Tunnel,
) -> Result<bool, String> {
    let Ok(addrs_iter) = (tunnel.local.host.as_str(), tunnel.local.port).to_socket_addrs() else {
        return Ok(false);
    };
    let targets: Vec<std::net::SocketAddr> = addrs_iter.collect();
    if targets.is_empty() {
        return Ok(false);
    }
    let listening_ips = forward.local_listening_ips();
    let mut any_bound = false;
    for addr in &targets {
        let bound = matches!(
            TcpListener::bind(addr),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse
        );
        if bound {
            any_bound = true;
            if !listening_ips.is_empty()
                && !listening_ips.iter().any(|ip| {
                    *ip == addr.ip() || (ip.is_unspecified() && ip.is_ipv4() == addr.ip().is_ipv4())
                })
            {
                return Err(format!(
                    "本地地址 {} 被其他进程占用，导致双栈监听不完整",
                    addr
                ));
            }
        }
    }
    if !any_bound {
        return Ok(false);
    }
    if let Some(pid) = forward.process_id() {
        crate::platform::verify_local_port_ownership(&targets, pid)?;
    }
    Ok(true)
}

fn describe_ready_exit(stderr: &[String]) -> String {
    if stderr.is_empty() {
        "OpenSSH 在就绪前退出".into()
    } else {
        format!(
            "OpenSSH 在就绪前退出：\n{}",
            stderr
                .iter()
                .rev()
                .take(8)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        )
    }
}

pub(crate) fn statuses_by_name<F>(
    runtime: &RuntimeStore<F>,
    config: &Config,
) -> HashMap<String, TunnelStatus> {
    let mut map: HashMap<String, TunnelStatus> = config
        .tunnels
        .iter()
        .filter_map(|tunnel| {
            runtime.status(&tunnel.id).map(|mut status| {
                if runtime.is_active(&tunnel.id)
                    && let Some(meta) = runtime.meta(&tunnel.id)
                    && !meta.same_route(tunnel)
                {
                    status.config_drift = Some(format!(
                        "运行中参数 ({}:{}) 与当前配置文件不一致，停止重启后按新配置生效",
                        meta.local_host, meta.local_port
                    ));
                }
                (tunnel.name.clone(), status)
            })
        })
        .collect();
    // 外部删除或替换隧道 ID 后，仍在运行的旧实例保留状态投影，避免失管。
    for (id, meta) in runtime.active_entries() {
        if config.tunnels.iter().any(|tunnel| tunnel.id == id) {
            continue;
        }
        if let Some(mut status) = runtime.status(id) {
            status.config_drift = Some(format!(
                "该转发 ({}:{}) 已从配置文件中移除，但仍在后台运行",
                meta.local_host, meta.local_port
            ));
            let key = if map.contains_key(&meta.name) {
                format!("{} [已移除:{id}]", meta.name)
            } else {
                meta.name.clone()
            };
            map.insert(key, status);
        }
    }
    map
}

pub(crate) fn retry_message(reason: &str, due: Instant) -> String {
    let seconds = due
        .saturating_duration_since(Instant::now())
        .as_secs_f32()
        .ceil() as u64;
    format!("{reason}\n约 {seconds} 秒后重试")
}

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn status(
    state: &str,
    message: Option<String>,
    alert_kind: Option<String>,
) -> TunnelStatus {
    TunnelStatus {
        state: state.into(),
        message,
        alert_kind,
        started_at_ms: None,
        reconnect_count: None,
        config_drift: None,
    }
}

pub(crate) fn running_status(
    started_at_ms: u64,
    reconnect_count: u32,
    warning: Option<String>,
) -> TunnelStatus {
    TunnelStatus {
        state: "running".into(),
        message: warning,
        alert_kind: None,
        started_at_ms: Some(started_at_ms),
        reconnect_count: (reconnect_count > 0).then_some(reconnect_count),
        config_drift: None,
    }
}

/// 停止全部转发，但保留监督线程与应用生命周期。
///
/// 供托盘“停止全部转发”和窗口销毁使用；`cleanup_forwards` 在应用真正退出时调用它。
/// 若有隧道正在被巡检线程持有句柄且在超时窗口内未完成回收，返回超时隧道 ID 列表。
pub(crate) fn stop_all_forwards(state: &AppState) -> Result<(), Vec<String>> {
    state.stop_epoch.fetch_add(1, Ordering::AcqRel);
    state.auto_start_cancelled_epoch.store(
        state.auto_start_epoch.load(Ordering::Acquire),
        Ordering::Release,
    );
    crate::supervisor::clear_pending(state);
    let ids = match state.runtime.lock() {
        Ok(runtime) => runtime.all_ids(),
        Err(poisoned) => poisoned.into_inner().all_ids(),
    };
    let mut wait_signals = Vec::new();
    for id in ids {
        let (stop_gen, forward, signal) = match state.runtime.lock() {
            Ok(mut runtime) => runtime.cancel(&id),
            Err(poisoned) => poisoned.into_inner().cancel(&id),
        };
        if let Some(signal) = signal {
            wait_signals.push((id, signal));
            continue;
        }
        let error = forward
            .map(|mut forward| forward.stop_forward().err())
            .unwrap_or(None);
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.finish_stop(&id, stop_gen, error);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut timed_out = Vec::new();
    for (id, signal) in wait_signals {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || !wait_stop_signal(&signal, remaining) {
            timed_out.push(id);
        }
    }
    if timed_out.is_empty() {
        Ok(())
    } else {
        Err(timed_out)
    }
}

pub(crate) fn cleanup_forwards(state: &AppState) {
    state.shutdown.store(true, Ordering::Release);
    if let Ok(mut runtime) = state.runtime.lock() {
        runtime.cancel_starting();
    }
    crate::supervisor::clear_pending(state);
    if let Ok(mut handle) = state.supervisor.lock()
        && let Some(handle) = handle.take()
    {
        let _ = handle.join();
    }
    let workers = match state.start_workers.lock() {
        Ok(mut workers) => workers.drain(..).collect::<Vec<_>>(),
        Err(poisoned) => poisoned.into_inner().drain(..).collect::<Vec<_>>(),
    };
    for worker in workers {
        let _ = worker.join();
    }
    let _ = stop_all_forwards(state);
    // 兜底：停止期间仍可能有 forward 在提交边缘，统一再取一次。
    let forwards = state
        .runtime
        .lock()
        .map(|mut runtime| runtime.drain_running())
        .unwrap_or_default();
    for mut forward in forwards {
        let _ = forward.stop_forward();
    }
}
