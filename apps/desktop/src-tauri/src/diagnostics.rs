use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    path::Path,
    time::Duration,
};

use ssh_forward_config::{Config, Host, Tunnel, TunnelType};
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
    id: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || diagnostics_for(&state, id.as_deref(), &name))
        .await
        .map_err(|error| format!("读取诊断日志失败：{error}"))?
}

fn diagnostics_for(state: &AppState, id: Option<&str>, name: &str) -> Result<String, String> {
    let (path, config, _) = crate::snapshot::load_active_config(state)?;
    let tunnel = crate::commands_support::find_tunnel(&config, id, name)?;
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
    id: Option<String>,
    instance_id: Option<u64>,
    probe_http: Option<bool>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let state = state.inner().clone();
    let should_probe = probe_http.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        build_tunnel_health_report(&state, id.as_deref(), instance_id, &name, should_probe)
    })
    .await
    .map_err(|error| format!("执行健康检查失败：{error}"))?
}

fn build_tunnel_health_report(
    state: &AppState,
    id: Option<&str>,
    instance_id: Option<u64>,
    name: &str,
    probe_http: bool,
) -> Result<String, String> {
    let (_, config, _) = crate::snapshot::load_active_config(state)?;
    let tunnel = crate::commands_support::find_tunnel(&config, id, name)?;
    let (status, active_meta, matched_instance, owner_pid) = {
        let runtime = state.runtime.lock().map_err(|_| "Tunnel 运行时锁不可用")?;
        let matched = instance_id.is_none_or(|expected| {
            runtime
                .active_instances(&config)
                .into_iter()
                .any(|item| item.tunnel_id == tunnel.id && item.instance_id == expected)
        });
        let pid = runtime
            .running(&tunnel.id)
            .and_then(crate::runtime::ForwardControl::process_id);
        (
            runtime.status(&tunnel.id),
            runtime
                .is_active(&tunnel.id)
                .then(|| runtime.meta(&tunnel.id).cloned())
                .flatten(),
            matched,
            pid,
        )
    };
    if !matched_instance {
        return Err("运行实例已变更或已停止，请刷新后重试".into());
    }
    let mut effective_config = config.clone();
    let mut effective_tunnel = tunnel.clone();
    let mut drift_banner = None;
    if let Some(meta) = active_meta
        && !meta.same_route_in_config(tunnel, &config)
    {
        effective_tunnel.host_id = meta.host_id.clone();
        effective_tunnel.kind = meta.kind;
        effective_tunnel.gateway_ports = meta.gateway_ports;
        effective_tunnel.local.host = meta.local_host.clone();
        effective_tunnel.local.port = meta.local_port;
        effective_tunnel.remote =
            meta.remote_host
                .as_ref()
                .zip(meta.remote_port)
                .map(|(host, port)| ssh_forward_config::Endpoint {
                    host: host.clone(),
                    port,
                });
        effective_config.settings.host_key_policy = meta.host_key_policy;
        let apply_hop = |hosts: &mut Vec<Host>, hop: &crate::runtime::HostHopSummary| {
            if let Some(existing) = hosts.iter_mut().find(|item| item.id == hop.id) {
                existing.hostname = hop.hostname.clone();
                existing.port = hop.port;
                existing.username = hop.username.clone();
                existing.auth.kind = hop.auth_kind.clone();
                existing.auth.private_key = hop.private_key.clone();
                existing.jump_host_id = hop.jump_host_id.clone();
                existing.proxy_command = hop.proxy_command.clone();
            } else {
                hosts.push(Host {
                    id: hop.id.clone(),
                    name: format!("运行实例主机({})", hop.hostname),
                    hostname: hop.hostname.clone(),
                    port: hop.port,
                    username: hop.username.clone(),
                    auth: ssh_forward_config::Auth {
                        kind: hop.auth_kind.clone(),
                        private_key: hop.private_key.clone(),
                        credential_id: None,
                        encrypted_password: None,
                    },
                    jump_host_id: hop.jump_host_id.clone(),
                    proxy_command: hop.proxy_command.clone(),
                    identities_only: hop.identities_only,
                    certificate_file: hop.certificate_file.clone(),
                    compression: hop.compression,
                    custom_options: hop.custom_options.clone(),
                    enabled: true,
                });
            }
        };
        if let Some(target_hop) = &meta.target_hop {
            apply_hop(&mut effective_config.hosts, target_hop);
        }
        if let Some(jump_hop) = &meta.jump_hop {
            apply_hop(&mut effective_config.hosts, jump_hop);
        }
        drift_banner = Some(format!(
            "[运行实例与配置不一致]\n当前仍按运行中实例参数 ({}:{}) 检查；配置文件已修改，重启隧道后按新配置生效。\n",
            meta.local_host, meta.local_port
        ));
    }
    let report = format_health_report_with_pid(
        &effective_config,
        &effective_tunnel,
        status.as_ref(),
        probe_http,
        owner_pid,
    );
    Ok(match drift_banner {
        Some(banner) => format!("{banner}\n{report}"),
        None => report,
    })
}

#[cfg_attr(not(test), allow(dead_code))]
fn format_health_report(
    config: &Config,
    tunnel: &Tunnel,
    status: Option<&TunnelStatus>,
    probe_http: bool,
) -> String {
    format_health_report_with_pid(config, tunnel, status, probe_http, None)
}

fn format_health_report_with_pid(
    config: &Config,
    tunnel: &Tunnel,
    status: Option<&TunnelStatus>,
    probe_http: bool,
    owner_pid: Option<u32>,
) -> String {
    let state_name = status.map_or("stopped", |item| item.state.as_str());
    let target_host = config.hosts.iter().find(|host| host.id == tunnel.host_id);
    let jump_host = target_host
        .and_then(|host| host.jump_host_id.as_deref())
        .and_then(|jump_id| config.hosts.iter().find(|host| host.id == jump_id));
    let mut lines = vec![
        format!("=== 隧道健康检查：{} ===", tunnel.name),
        "[路由与解析]".into(),
        format!("类型：{}", tunnel_type_label(tunnel.kind)),
        format!("路由路径：{}", format_tunnel_route(config, tunnel)),
        "".into(),
        "[运行状态与配置一致性]".into(),
        format!("运行状态：{state_name}"),
    ];
    if let Some(item) = status {
        if let Some(message) = item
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
        if let Some(drift) = item
            .config_drift
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            lines.push(format!("配置一致性：{drift}"));
        }
    }
    lines.push("".into());
    lines.push("[分段验证证据]".into());
    let policy = format!("{:?}", config.settings.host_key_policy);
    let auth_summary = match (jump_host, target_host) {
        (Some(jump), Some(target)) => format!(
            "跳板机({}: {:?}) -> 目标机({}: {:?})，策略 {}",
            jump.name, jump.auth.kind, target.name, target.auth.kind, policy
        ),
        (None, Some(target)) => format!(
            "目标机({}: {:?})，策略 {}",
            target.name, target.auth.kind, policy
        ),
        _ => format!("未知服务器，策略 {}", policy),
    };
    lines.push(format!("SSH 认证与指纹：{auth_summary}"));
    match tunnel.kind {
        TunnelType::Remote => {
            let remote_ep = tunnel.remote.as_ref().map_or_else(
                || "未配置".into(),
                |remote| format!("{}:{}", remote.host, remote.port),
            );
            let listen_note = if state_name == "running" {
                format!("由远端 SSH 服务端监听 {remote_ep}（已收到绑定确认），本机不监听该端口")
            } else {
                format!("未验证远端监听（隧道未运行，预期由远端监听 {remote_ep}）")
            };
            lines.push(format!("端口监听归属：{listen_note}"));
            lines.push("业务层探测：未发送应用层请求".into());
        }
        TunnelType::Local | TunnelType::Dynamic => {
            let probe_addr = local_probe_addr(&tunnel.local.host, tunnel.local.port);
            if state_name != "running" {
                lines.push(
                    "本地端口监听归属：隧道未运行（跳过端口探测，避免误判其它进程占用）".into(),
                );
                lines.push("业务层探测：未发送应用层请求".into());
            } else {
                match connect_local(probe_addr) {
                    Ok(mut stream) => {
                        let ownership_error = owner_pid.and_then(|pid| {
                            crate::platform::verify_local_port_ownership(&[probe_addr], pid).err()
                        });
                        if let Some(err) = ownership_error {
                            lines.push(format!(
                                "本地端口监听归属：异常（端口 {probe_addr} 虽可连通，但{err}）"
                            ));
                            lines.push(
                                "业务层探测：未发送应用层请求（端口非当前 SSH 实例持有）".into(),
                            );
                        } else {
                            lines.push(format!("本地端口监听归属：正常（已连通 {}）", probe_addr));
                            if probe_http {
                                lines.push(format!(
                                    "业务层探测（HTTP 只读）：{}",
                                    probe_http_head(&mut stream)
                                ));
                            } else {
                                lines.push(
                                    "业务层探测：仅验证本地端口连通性，未发送应用层请求".into(),
                                );
                            }
                        }
                    }
                    Err(error) => {
                        lines.push(format!(
                            "本地端口监听归属：未连通（{}：{error}）",
                            probe_addr
                        ));
                        lines.push("业务层探测：未发送应用层请求".into());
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
#[path = "diagnostics_tests.rs"]
mod tests;
