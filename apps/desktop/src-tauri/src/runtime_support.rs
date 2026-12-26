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
}

pub(crate) trait ForwardControl {
    fn running(&mut self) -> Result<bool, String>;
    fn stop_forward(&mut self) -> Result<(), String>;
    fn exit_stderr_tail(&mut self) -> Vec<String>;
    fn local_forward_confirmed(&self) -> bool {
        true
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
    fn local_forward_confirmed(&self) -> bool {
        OpenSshForward::local_forward_confirmed(self)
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
                if forward.local_forward_confirmed()
                    && is_port_bound(&tunnel.local.host, tunnel.local.port)
                {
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

/// 通过“再次 bind 同一地址是否返回 `AddrInUse`”判断监听是否已建立。
///
/// 相比直接 TCP connect，本方法不会向远端目标发起一次真实转发，
/// 避免启动/重连探活对数据库、SMTP 等对连接敏感的服务产生副作用。
fn is_port_bound(host: &str, port: u16) -> bool {
    let Ok(addresses) = (host, port).to_socket_addrs() else {
        return false;
    };
    addresses.into_iter().any(|address| {
        matches!(
            TcpListener::bind(address),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse
        )
    })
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
    config
        .tunnels
        .iter()
        .filter_map(|tunnel| {
            runtime
                .status(&tunnel.id)
                .map(|status| (tunnel.name.clone(), status))
        })
        .collect()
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
    }
}

/// 停止全部转发，但保留监督线程与应用生命周期。
///
/// 供托盘“停止全部转发”和窗口销毁使用；`cleanup_forwards` 在应用真正退出时调用它。
pub(crate) fn stop_all_forwards(state: &AppState) {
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
            wait_signals.push(signal);
            continue;
        }
        let error = forward
            .map(|mut forward| forward.stop_forward().err())
            .unwrap_or(None);
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.finish_stop(&id, stop_gen, error);
        }
    }
    for signal in wait_signals {
        let _ = wait_stop_signal(&signal, Duration::from_secs(5));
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
    stop_all_forwards(state);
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

#[cfg(test)]
mod tests {
    use super::is_port_bound;

    #[test]
    fn detects_a_bound_listening_port_without_connecting() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(is_port_bound("127.0.0.1", port));
    }
}
