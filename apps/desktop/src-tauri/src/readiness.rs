use super::{ForwardControl, StartTicket};
use ssh_forward_config::{Tunnel, TunnelType};
use std::{
    io,
    net::{TcpListener, ToSocketAddrs},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

const READY_POLL: Duration = Duration::from_millis(40);
const READY_TIMEOUT_MAX: Duration = Duration::from_secs(30);

pub(crate) fn wait_until_ready<F: ForwardControl>(
    live: &Mutex<Option<F>>,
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
        let mut guard = live.lock().map_err(|_| "SSH 握手状态不可用")?;
        let forward = guard.as_mut().ok_or("Tunnel 启动已取消")?;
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
        drop(guard);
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
