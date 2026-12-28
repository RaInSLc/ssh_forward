//! Optional TCP transport for plain numeric Windows destinations. OpenSSH still
//! owns authentication, host-key checks, encryption and every forwarding channel.
use super::{Meter, pipe, pump};
use crate::{ConnectionSpec, ForwardSpec, SshError, connection, jump};
use std::{
    env,
    ffi::OsString,
    io,
    net::{IpAddr, Shutdown, SocketAddr, TcpStream},
    os::windows::io::AsRawSocket,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use windows_sys::Win32::{
    Networking::WinSock::{
        SIO_TCP_INFO, SO_KEEPALIVE, SOL_SOCKET, TCP_INFO_v0, WSAGetLastError, WSAIoctl, setsockopt,
    },
    System::SystemInformation::GetTickCount64,
};

pub(crate) const DIRECT: &str = "SSH_FORWARD_DIRECT_SOCKET";

#[derive(Clone, Copy)]
pub struct DirectTransport {
    pub pid: u32,
    pub rtt_us: Option<u32>,
    pub retransmitted_bytes: Option<u32>,
}

fn config_absent(root: Option<OsString>, relative: &str) -> bool {
    let Some(dir) = root.map(PathBuf::from).filter(|s| s.is_absolute()) else {
        return false;
    };
    matches!(
        std::fs::symlink_metadata(dir.join(relative)),
        Err(e) if e.kind() == io::ErrorKind::NotFound
    )
}

pub(crate) enum Monitoring {
    Off,
    Active(Meter),
    Unavailable(&'static str),
}

impl Monitoring {
    pub(crate) fn active(&self) -> Option<&Meter> {
        match self {
            Self::Active(meter) => Some(meter),
            _ => None,
        }
    }

    pub(crate) fn note(&self) -> Option<&'static str> {
        match self {
            Self::Unavailable(note) => Some(note),
            _ => None,
        }
    }
}

fn plain_target(spec: &ForwardSpec<'_>) -> Result<SocketAddr, &'static str> {
    if spec.jump_host.is_some() || spec.host.proxy_command.is_some() {
        return Err("已配置代理，保留原 SSH 路由");
    }
    if !spec.host.custom_options.is_empty() || !spec.tunnel.custom_options.is_empty() {
        return Err("已设置自定义 SSH 选项，保留原 SSH 路由");
    }
    let name = spec.host.hostname.trim();
    let plain = name
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(name);
    let ip: IpAddr = plain.parse().map_err(|_| "域名或别名由 OpenSSH 解析")?;
    if ip.is_unspecified() || ip.is_multicast() {
        return Err("目标地址不支持直连计量");
    }
    Ok(SocketAddr::new(ip, spec.host.port))
}

fn direct_plan(spec: &ForwardSpec<'_>) -> Result<(SocketAddr, String), &'static str> {
    // Do not override routes, aliases or options from an existing SSH config.
    let endpoint = plain_target(spec)?;
    if env::var_os("SSH_FORWARD_NATIVE_DIRECT").is_some() {
        return Err("已选择原生 OpenSSH 直连");
    }
    if !config_absent(env::var_os("USERPROFILE"), r".ssh\config")
        || !config_absent(env::var_os("ProgramData"), r"ssh\ssh_config")
    {
        return Err("存在或无法排除客户端配置，保留原 SSH 路由");
    }
    let proxy = env::current_exe()
        .ok()
        .and_then(|exe| proxy_option(&exe))
        .ok_or("程序路径不支持直连计量")?;
    Ok((endpoint, proxy))
}

pub(crate) fn prepare_forward(
    spec: &ForwardSpec<'_>,
    monitor: bool,
    connection: &ConnectionSpec<'_>,
    mut arguments: Vec<String>,
) -> Result<(Command, Monitoring), SshError> {
    let options = &spec.tunnel.custom_options;
    const NO_COUNTER: &str = "无法创建传输计数器";
    if !monitor || spec.jump_host.is_some() {
        let mut cmd = connection.prepare(arguments, None, options)?;
        let mode = if monitor {
            Meter::prepare(&mut cmd)
                .map(Monitoring::Active)
                .unwrap_or(Monitoring::Unavailable(NO_COUNTER))
        } else {
            Monitoring::Off
        };
        return Ok((cmd, mode));
    }
    let plan = direct_plan(spec).and_then(|(endpoint, proxy)| {
        let (meter, id) = make_meter().ok_or(NO_COUNTER)?;
        Ok((endpoint, proxy, meter, id))
    });
    let (endpoint, proxy, meter, id) = match plan {
        Ok(data) => data,
        Err(note) => {
            let cmd = connection.prepare(arguments, None, options)?;
            return Ok((cmd, Monitoring::Unavailable(note)));
        }
    };
    connection::option(&mut arguments, &proxy);
    let mut cmd = connection.prepare(arguments, None, options)?;
    let settings = spec.settings;
    let address = serde_json::to_string(&(
        endpoint,
        settings.connect_timeout_seconds,
        settings.tcp_keep_alive,
    ))
    .map_err(io::Error::other)
    .map_err(SshError::Start)?;
    cmd.env(DIRECT, address).env(super::ENV, id.to_string());
    Ok((cmd, Monitoring::Active(meter)))
}

fn proxy_option(exe: &Path) -> Option<String> {
    let path = exe.to_str()?;
    if path.contains(['\r', '\n', '"', '$']) {
        return None;
    }
    Some(format!(
        "ProxyCommand={} {}",
        jump::quote_executable(exe),
        jump::PROXY_FLAG
    ))
}

fn make_meter() -> Option<(Meter, uuid::Uuid)> {
    let id = uuid::Uuid::new_v4();
    Some((Meter::mapping(id, true)?, id))
}

fn tick() -> u64 {
    // SAFETY: this Win32 call reads a monotonic, system-wide millisecond counter.
    unsafe { GetTickCount64() }
}

impl Meter {
    pub(crate) fn direct_info(&self) -> Option<DirectTransport> {
        let c = self.counters();
        let pid = c.direct_pid.load(Ordering::Acquire) as u32;
        if pid == 0 {
            return None;
        }
        let now = tick();
        c.requested.store(now, Ordering::Relaxed);
        let at = c.path_tick.load(Ordering::Acquire);
        let value = c.path.load(Ordering::Relaxed);
        let valid = at != 0 && now.saturating_sub(at) < 3200;
        let rtt = (value >> 32) as u32;
        Some(DirectTransport {
            pid,
            rtt_us: (valid && rtt != u32::MAX && rtt > 0).then_some(rtt),
            retransmitted_bytes: valid.then_some(value as u32),
        })
    }
}

fn keep_alive(stream: &TcpStream, enabled: bool) -> io::Result<()> {
    let value = i32::from(enabled);
    // SAFETY: the live socket is borrowed for the call. The option uses a BOOL.
    let result = unsafe {
        setsockopt(
            stream.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_KEEPALIVE,
            std::ptr::from_ref(&value).cast(),
            size_of::<i32>() as i32,
        )
    };
    if result != 0 {
        // SAFETY: read the calling thread's last Winsock error immediately.
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    Ok(())
}

fn path_info(stream: &TcpStream) -> Option<u64> {
    let version = 0u32;
    let mut output = TCP_INFO_v0::default();
    let mut bytes = 0;
    let size = size_of::<TCP_INFO_v0>() as u32;
    // SAFETY: synchronous ioctl on our own socket. Input DWORD selects version
    // zero. The initialized output and byte count are live until it returns.
    let result = unsafe {
        WSAIoctl(
            stream.as_raw_socket() as usize,
            SIO_TCP_INFO,
            std::ptr::from_ref(&version).cast(),
            size_of::<u32>() as u32,
            std::ptr::from_mut(&mut output).cast(),
            size,
            &mut bytes,
            std::ptr::null_mut(),
            None,
        )
    };
    (result == 0 && bytes == size)
        .then_some((u64::from(output.RttUs) << 32) | u64::from(output.BytesRetrans))
}

fn sample_path(stream: TcpStream, meter: Arc<Meter>) {
    let c = meter.counters();
    loop {
        let now = tick();
        let requested = c.requested.load(Ordering::Relaxed);
        if requested > 0 && now.saturating_sub(requested) < 3500 {
            if let Some(values) = path_info(&stream) {
                c.path.store(values, Ordering::Relaxed);
                c.path_tick.store(now, Ordering::Release);
            } else {
                c.path_tick.store(0, Ordering::Release);
            }
        }
        std::thread::sleep(Duration::from_millis(800));
    }
}

/// Only runs in a disposable managed helper, with the same lifetime as the SSH
/// child. A half-close of the uploading pipe must still drain the server reply.
pub(crate) fn run_direct(value: OsString) -> io::Result<i32> {
    let meter = Arc::new(Meter::from_environment().ok_or(io::ErrorKind::InvalidInput)?);
    let (addr, timeout, keep): (SocketAddr, u16, bool) =
        serde_json::from_str(value.to_str().ok_or(io::ErrorKind::InvalidInput)?)?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(u64::from(timeout.max(1))))?;
    stream.set_nodelay(true)?;
    keep_alive(&stream, keep)?;
    let mut writer = stream.try_clone()?;
    let send = Arc::clone(&meter);
    std::thread::Builder::new()
        .name("ssh-send".into())
        .spawn(move || {
            let result = pump(
                pipe::Stream(io::stdin()),
                &mut writer,
                &send.counters().sent,
            );
            let _ = writer.shutdown(if result.is_ok() {
                Shutdown::Write
            } else {
                Shutdown::Both
            });
        })?;
    let c = meter.counters();
    if let Ok(socket) = stream.try_clone() {
        let reader = Arc::clone(&meter);
        let _ = std::thread::Builder::new()
            .name("ssh-tcp-info".into())
            .spawn(move || sample_path(socket, reader));
    }
    c.direct_pid
        .store(u64::from(std::process::id()), Ordering::Release);
    c.ready.store(1, Ordering::Release);
    pump(stream, pipe::Stream(io::stdout()), &c.received)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(host: &str, proxy: bool, option: bool) -> Result<SocketAddr, &'static str> {
        let mut cfg: ssh_forward_config::Config = serde_json::from_value(serde_json::json!({
            "version":2,"hosts":[{
                "id":"h","name":"h","hostname":host,"port":2200,
                "username":"example","auth":{"type":"ssh_agent"}
            }],
            "tunnels":[{"id":"f","host_id":"h","name":"loop","type":"local",
                "local":{"host":"127.0.0.1","port":4400},
                "remote":{"host":"localhost","port":8000}
            }]
        }))
        .unwrap();
        if proxy {
            cfg.hosts[0].proxy_command = Some("example".into());
        }
        if option {
            cfg.tunnels[0].custom_options.push("LogLevel=ERROR".into());
        }
        plain_target(&ForwardSpec {
            host: &cfg.hosts[0],
            tunnel: &cfg.tunnels[0],
            settings: &cfg.settings,
            jump_host: None,
            known_hosts: None,
            log_path: None,
        })
    }

    #[test]
    fn only_plain_unicast_addresses_are_eligible() {
        assert_eq!(
            address("[::1]", false, false).unwrap(),
            "[::1]:2200".parse().unwrap()
        );
        assert_eq!(address("127.0.0.1", false, false).unwrap().port(), 2200);
        for name in ["::", "0.0.0.0", "239.0.0.1", "alias.example", "localhost"] {
            assert!(address(name, false, false).is_err());
        }
        assert!(address("127.0.0.1", true, false).is_err());
        assert!(address("127.0.0.1", false, true).is_err());
    }

    #[test]
    fn config_checks_fail_closed_and_proxy_quotes_percent() {
        assert!(!config_absent(None, "config"));
        assert!(!config_absent(Some("relative".into()), "config"));
        let exe = env::current_exe().unwrap();
        let parent = exe.parent().unwrap().as_os_str().to_owned();
        assert!(!config_absent(
            Some(parent.clone()),
            exe.file_name().unwrap().to_str().unwrap()
        ));
        assert!(config_absent(
            Some(parent),
            &uuid::Uuid::new_v4().to_string()
        ));
        assert!(proxy_option(Path::new("bad\nname")).is_none());
        assert!(proxy_option(Path::new("bad$name")).is_none());
        assert!(
            proxy_option(Path::new("a %s b.exe"))
                .unwrap()
                .contains("\"a %%s b.exe\"")
        );
    }

    #[test]
    fn direct_tcp_path_is_bound_to_its_pid_and_expires_independently_of_bytes() {
        let (meter, _) = make_meter().unwrap();
        assert!(meter.direct_info().is_none());
        let c = meter.counters();
        c.direct_pid.store(123, Ordering::Release);
        c.ready.store(1, Ordering::Release);
        c.sent.store(1400, Ordering::Release);
        c.path.store((231u64 << 32) | 17, Ordering::Relaxed);
        c.path_tick.store(tick(), Ordering::Release);
        let info = meter.direct_info().unwrap();
        assert_eq!(info.pid, 123);
        assert_eq!(info.rtt_us, Some(231));
        assert_eq!(info.retransmitted_bytes, Some(17));
        c.path_tick
            .store(tick().saturating_sub(5000), Ordering::Release);
        let old = meter.direct_info().unwrap();
        assert!(old.rtt_us.is_none());
        assert!(old.retransmitted_bytes.is_none());
        assert_eq!(meter.totals(), Some((1400, 0)));
    }
}
