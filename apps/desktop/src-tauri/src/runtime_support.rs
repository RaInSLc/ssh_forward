use std::{
    collections::{HashMap, VecDeque},
    net::{TcpStream, ToSocketAddrs},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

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
    pub(crate) pending_starts:
        Arc<Mutex<VecDeque<(String, crate::orchestration::StartSource, u64)>>>,
    pub(crate) config_generation: Arc<AtomicU64>,
    pub(crate) auto_start_epoch: Arc<AtomicU64>,
    pub(crate) supervisor_health: Arc<Mutex<SupervisorHealth>>,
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
    fn channel_warning(&self) -> Option<String> {
        self.recent_channel_warning()
    }
}

const READY_POLL: Duration = Duration::from_millis(40);
const READY_TIMEOUT_MAX: Duration = Duration::from_secs(30);
const REMOTE_READY_WINDOW: Duration = Duration::from_millis(1500);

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
    let deadline = Instant::now()
        + if tunnel.kind == TunnelType::Remote {
            timeout.min(REMOTE_READY_WINDOW)
        } else {
            timeout
        };
    loop {
        if ticket.cancelled() {
            return Err("Tunnel 启动已取消".into());
        }
        if !forward.running()? {
            return Err(describe_ready_exit(&forward.exit_stderr_tail()));
        }
        match tunnel.kind {
            // 反向转发的监听端在远端，本机探测不到；而 OpenSSH 恒定携带
            // ExitOnForwardFailure=yes，远端绑定失败时进程必然退出（见 ssh.c 的
            // ssh_confirm_remote_forward）。因此「进程仍存活」本身就是绑定已成功的
            // 充分证据，等宽限窗口结束即可给出确定结论。
            TunnelType::Remote => {
                if Instant::now() >= deadline {
                    return Ok(());
                }
            }
            _ => {
                if can_connect(&tunnel.local.host, tunnel.local.port) {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "OpenSSH 未在就绪窗口内监听 {}:{}",
                        tunnel.local.host, tunnel.local.port
                    ));
                }
            }
        }
        thread::sleep(READY_POLL);
    }
}

fn can_connect(host: &str, port: u16) -> bool {
    (host, port)
        .to_socket_addrs()
        .ok()
        .into_iter()
        .flatten()
        .any(|address| TcpStream::connect_timeout(&address, Duration::from_millis(40)).is_ok())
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
    let forwards = state
        .runtime
        .lock()
        .map(|mut runtime| runtime.drain_running())
        .unwrap_or_default();
    for mut forward in forwards {
        let _ = forward.stop_forward();
    }
}
