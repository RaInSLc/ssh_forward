use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    path::Path,
    time::Duration,
};

use ssh_forward_config::{Config, Host, Tunnel, TunnelType, load};
use ssh_forward_core::tunnel_log_path;
use ssh_forward_ssh::rotated_log_path;
use tauri::State;

use crate::runtime::{AppState, TunnelStatus};

const DIAGNOSTIC_LINE_LIMIT: usize = 200;
const LOG_TAIL_READ_BYTES: u64 = 64 * 1024;
const LOG_TAIL_WINDOW_GROWTH: u64 = 4;
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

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
    let (path, config, _) = crate::snapshot::load_active_config(state)?;
    let tunnel = config
        .tunnels
        .iter()
        .find(|item| item.name == name)
        .ok_or_else(|| format!("未找到 Tunnel '{name}'"))?;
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
pub(crate) async fn check_tunnel_health(
    name: String,
    probe_http: Option<bool>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let state = state.inner().clone();
    let should_probe = probe_http.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        build_tunnel_health_report(&state, &name, should_probe)
    })
    .await
    .map_err(|error| format!("执行健康检查失败：{error}"))?
}

fn build_tunnel_health_report(
    state: &AppState,
    name: &str,
    probe_http: bool,
) -> Result<String, String> {
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = load(&path).map_err(|error| error.to_string())?;
    let tunnel = config
        .tunnels
        .iter()
        .find(|item| item.name == name)
        .ok_or_else(|| format!("未找到 Tunnel '{name}'"))?;
    let status = state
        .runtime
        .lock()
        .map_err(|_| "Tunnel 运行时锁不可用")?
        .status(&tunnel.id);
    Ok(format_health_report(
        &config,
        tunnel,
        status.as_ref(),
        probe_http,
    ))
}

fn format_health_report(
    config: &Config,
    tunnel: &Tunnel,
    status: Option<&TunnelStatus>,
    probe_http: bool,
) -> String {
    let mut lines = vec![
        format!("=== 隧道健康检查：{} ===", tunnel.name),
        format!("类型：{}", tunnel_type_label(tunnel.kind)),
        format!("路由路径：{}", format_tunnel_route(config, tunnel)),
    ];
    let state_name = status.map_or("stopped", |item| item.state.as_str());
    lines.push(format!("运行状态：{state_name}"));
    if let Some(item) = status
        && let Some(message) = item
            .message
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    {
        let label = if state_name == "running" {
            "通道告警"
        } else {
            "状态说明"
        };
        lines.push(format!("{label}：{}", message.trim()));
    }
    match tunnel.kind {
        TunnelType::Remote => {
            let remote_ep = tunnel.remote.as_ref().map_or_else(
                || "未配置".into(),
                |remote| format!("{}:{}", remote.host, remote.port),
            );
            lines.push(format!(
                "端口监听：由远端 SSH 服务端监听 {remote_ep}，本机不监听该端口"
            ));
        }
        TunnelType::Local | TunnelType::Dynamic => {
            let probe_addr = local_probe_addr(&tunnel.local.host, tunnel.local.port);
            if state_name != "running" {
                lines.push("本地端口监听：隧道未运行（跳过端口探测，避免误判其它进程占用）".into());
            } else {
                match connect_local(probe_addr) {
                    Ok(mut stream) => {
                        lines.push(format!("本地端口监听：正常（已连通 {}）", probe_addr));
                        if probe_http {
                            lines.push(format!("HTTP 只读探测：{}", probe_http_head(&mut stream)));
                        } else {
                            lines.push("仅验证本地端口连通性，未发送应用层请求".into());
                        }
                    }
                    Err(error) => {
                        lines.push(format!("本地端口监听：未连通（{}：{error}）", probe_addr));
                    }
                }
            }
        }
    }
    lines.join("\n")
}

fn tunnel_type_label(kind: TunnelType) -> &'static str {
    match kind {
        TunnelType::Local => "本地转发 (-L)",
        TunnelType::Remote => "远程转发 (-R)",
        TunnelType::Dynamic => "动态代理 (-D / SOCKS5)",
    }
}

pub(crate) fn format_tunnel_route(config: &Config, tunnel: &Tunnel) -> String {
    let target = config.hosts.iter().find(|host| host.id == tunnel.host_id);
    let jump = target
        .and_then(|host| host.jump_host_id.as_deref())
        .and_then(|jump_id| config.hosts.iter().find(|host| host.id == jump_id));
    let target_label = target.map_or_else(|| "未知服务器".into(), host_label);
    let hop_chain = match jump {
        Some(jump_host) => format!(
            "本机 -> 跳板机({}) -> 目标机({target_label})",
            host_label(jump_host)
        ),
        None => format!("本机 -> 目标机({target_label})"),
    };
    let local_ep = format!("{}:{}", tunnel.local.host, tunnel.local.port);
    let remote_ep = tunnel.remote.as_ref().map_or_else(
        || "未配置".into(),
        |remote| format!("{}:{}", remote.host, remote.port),
    );
    match tunnel.kind {
        TunnelType::Local => {
            let note = tunnel
                .remote
                .as_ref()
                .filter(|remote| is_loopback_name(&remote.host))
                .map_or_else(String::new, |remote| {
                    format!("（注意：{} 由目标机 {target_label} 解析）", remote.host)
                });
            format!("{hop_chain} -> 远端服务({remote_ep})；本机监听 {local_ep}{note}")
        }
        TunnelType::Remote => format!(
            "远端监听({remote_ep} @ {target_label}) -> 经 SSH 反向回传 -> 本机服务({local_ep})；链路：{hop_chain}（注意：流量由目标机返回本机）"
        ),
        TunnelType::Dynamic => format!(
            "{hop_chain} -> 动态目标（SOCKS5 出口位于目标机 {target_label}）；本机监听 {local_ep}"
        ),
    }
}

fn host_label(host: &Host) -> String {
    format!("{} ({}:{})", host.name, host.hostname, host.port)
}

fn is_loopback_name(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "localhost")
}

fn local_probe_addr(host: &str, port: u16) -> SocketAddr {
    let connect_host = match host {
        "0.0.0.0" | "*" | "" => "127.0.0.1",
        "::" => "::1",
        other => other,
    };
    if let Ok(ip) = connect_host.parse::<IpAddr>() {
        return SocketAddr::new(ip, port);
    }
    (connect_host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut iter| iter.next())
        .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], port)))
}

fn connect_local(addr: SocketAddr) -> std::io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT)?;
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    Ok(stream)
}

fn probe_http_head(stream: &mut TcpStream) -> String {
    const REQUEST: &[u8] = b"HEAD / HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if let Err(error) = stream.write_all(REQUEST) {
        return format!("发送 HEAD 请求失败（{error}）");
    }
    let mut reader = BufReader::new(stream.take(256));
    let mut status_line = String::new();
    match reader.read_line(&mut status_line) {
        Ok(0) => "远端未返回 HTTP 响应（非 HTTP 服务或连接已关闭）".into(),
        Ok(_) => {
            let trimmed = status_line.trim();
            if trimmed.starts_with("HTTP/") {
                format!("已响应（{trimmed}）")
            } else {
                "端口已连通，但首行非标准 HTTP 状态行".into()
            }
        }
        Err(error) => format!("读取响应超时或失败（{error}）"),
    }
}

pub(crate) fn read_log_tail(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut window = LOG_TAIL_READ_BYTES;
    loop {
        let start = len.saturating_sub(window);
        let mut reader = std::io::BufReader::new(&file);
        use std::io::{Seek, SeekFrom};
        reader.seek(SeekFrom::Start(start)).ok()?;
        let mut buffer = Vec::new();
        use std::io::Read;
        reader.read_to_end(&mut buffer).ok()?;
        let slice = if start > 0 {
            buffer
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(&buffer[..], |index| &buffer[index + 1..])
        } else {
            &buffer[..]
        };
        let content = String::from_utf8_lossy(slice);
        let lines: Vec<&str> = content.lines().collect();
        if start == 0 || lines.len() >= DIAGNOSTIC_LINE_LIMIT {
            return Some(lines[lines.len().saturating_sub(DIAGNOSTIC_LINE_LIMIT)..].join("\n"));
        }
        window = window.saturating_mul(LOG_TAIL_WINDOW_GROWTH);
    }
}

pub(crate) fn remove_tunnel_logs(config_path: &Path, tunnel_id: &str) {
    let path = tunnel_log_path(config_path, tunnel_id);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(rotated_log_path(&path));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ssh-forward-main-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_last_two_hundred_lines() {
        let dir = temp_dir("tail");
        let path = dir.join("tunnel.log");
        let content: String = (0..10_000).map(|i| format!("line-{i:04}\n")).collect();
        std::fs::write(&path, content).unwrap();
        let tail = read_log_tail(&path).unwrap();
        let lines: Vec<_> = tail.lines().collect();
        assert_eq!(lines.len(), DIAGNOSTIC_LINE_LIMIT);
        assert_eq!(lines.first(), Some(&"line-9800"));
        assert_eq!(lines.last(), Some(&"line-9999"));
    }

    #[test]
    fn reads_log_tail_after_window_growth() {
        let dir = temp_dir("growth");
        let path = dir.join("tunnel.log");
        let payload = "x".repeat(1020);
        let content: String = (0..80).map(|i| format!("{i:02}-{payload}\n")).collect();
        assert_eq!(content.len(), 80 * 1024);
        std::fs::write(&path, content).unwrap();
        let tail = read_log_tail(&path).unwrap();
        let lines: Vec<_> = tail.lines().collect();
        assert_eq!(lines.len(), 80);
        assert!(lines.first().unwrap().starts_with("00-"));
        assert!(lines.last().unwrap().starts_with("79-"));
    }

    #[test]
    fn removes_current_and_rotated_logs() {
        let dir = temp_dir("cleanup");
        let config = dir.join("config.json");
        let log = tunnel_log_path(&config, "tunnel-id");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(&log, "current").unwrap();
        std::fs::write(rotated_log_path(&log), "rotated").unwrap();
        remove_tunnel_logs(&config, "tunnel-id");
        assert!(!log.exists());
        assert!(!rotated_log_path(&log).exists());
    }

    #[test]
    fn tail_does_not_split_multibyte_characters() {
        let dir = temp_dir("multibyte");
        let path = dir.join("tunnel.log");
        let content: String = (0..6000).map(|i| format!("日志-{i:04}\n")).collect();
        std::fs::write(&path, content).unwrap();
        let tail = read_log_tail(&path).unwrap();
        assert!(!tail.contains('\u{FFFD}'));
        assert_eq!(tail.lines().last(), Some("日志-5999"));
    }

    #[test]
    fn missing_log_has_no_tail() {
        assert!(read_log_tail(&temp_dir("missing").join("missing.log")).is_none());
    }

    #[test]
    fn formats_jump_and_remote_tunnel_routes() {
        let mut config = Config::default();
        let jump = Host {
            id: "jump-1".into(),
            name: "bastion".into(),
            hostname: "10.0.0.1".into(),
            port: 22,
            username: "ops".into(),
            auth: ssh_forward_config::Auth::default(),
            jump_host_id: None,
            proxy_command: None,
            identities_only: None,
            certificate_file: None,
            compression: None,
            custom_options: vec![],
            enabled: true,
        };
        let target = Host {
            id: "target-1".into(),
            name: "app".into(),
            hostname: "10.0.1.2".into(),
            port: 2222,
            username: "app".into(),
            auth: ssh_forward_config::Auth::default(),
            jump_host_id: Some("jump-1".into()),
            proxy_command: None,
            identities_only: None,
            certificate_file: None,
            compression: None,
            custom_options: vec![],
            enabled: true,
        };
        config.hosts = vec![jump, target];
        let local_tunnel = Tunnel {
            id: "t-local".into(),
            name: "web".into(),
            kind: TunnelType::Local,
            host_id: "target-1".into(),
            local: ssh_forward_config::Endpoint {
                host: "127.0.0.1".into(),
                port: 8080,
            },
            remote: Some(ssh_forward_config::Endpoint {
                host: "127.0.0.1".into(),
                port: 80,
            }),
            gateway_ports: false,
            custom_options: vec![],
            auto_start: false,
            auto_reconnect: true,
            auto_open_browser: false,
            browser_path: None,
            enabled: true,
        };
        let local_route = format_tunnel_route(&config, &local_tunnel);
        assert!(local_route.contains("跳板机(bastion (10.0.0.1:22))"));
        assert!(local_route.contains("目标机(app (10.0.1.2:2222))"));
        assert!(local_route.contains("由目标机"));

        let mut remote_tunnel = local_tunnel;
        remote_tunnel.kind = TunnelType::Remote;
        let remote_route = format_tunnel_route(&config, &remote_tunnel);
        assert!(remote_route.contains("反向回传"));
        assert!(remote_route.contains("由目标机返回本机"));
    }

    #[test]
    fn http_head_probe_reads_status_line_without_body() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req = [0u8; 128];
            let _ = conn.read(&mut req);
            let _ = conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nsecret");
        });
        let mut client = connect_local(addr).unwrap();
        let result = probe_http_head(&mut client);
        server.join().unwrap();
        assert!(result.contains("HTTP/1.1 200 OK"));
        assert!(!result.contains("secret"));
    }
}
