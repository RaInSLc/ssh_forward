use super::*;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ssh-forward-main-{}-{tag}", std::process::id()));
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

#[test]
fn default_health_report_includes_segmented_evidence_without_app_requests() {
    let config = Config::default();
    let tunnel: Tunnel = serde_json::from_value(serde_json::json!({
        "id": "t1", "name": "web", "host_id": "h1", "type": "local",
        "local": {"host": "127.0.0.1", "port": 18080},
        "remote": {"host": "127.0.0.1", "port": 80}
    }))
    .unwrap();
    let report = format_health_report(&config, &tunnel, None, false);
    assert!(report.contains("[路由与解析]"));
    assert!(report.contains("[分段验证证据]"));
    assert!(report.contains("未发送应用层请求"));
}

#[test]
fn absent_owner_never_sends_http_or_claims_listener() {
    let tunnel: Tunnel = serde_json::from_value(serde_json::json!({
        "id": "x", "name": "test", "host_id": "a", "type": "local",
        "local": {"host": "::1", "port": 18080},
        "remote": {"host": "2001:db8::10", "port": 8080}
    }))
    .unwrap();
    let status = crate::runtime_support::running_status(1, 0, None);
    let report = format_health_report(&Config::default(), &tunnel, Some(&status), true);
    assert!(report.contains("未确认"));
    assert!(report.contains("未发送应用层请求"));
    assert!(report.contains("[::1]:18080"));
    assert!(report.contains("[2001:db8::10]:8080"));
}

#[cfg(windows)]
#[test]
fn a_replacement_listener_receives_no_health_connection() {
    let replacement = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = replacement.local_addr().unwrap();
    replacement.set_nonblocking(true).unwrap();
    let unrelated = std::process::id().wrapping_add(1);
    for http in [false, true] {
        assert!(checked_probe(address, Some(unrelated), http).is_err());
        assert_eq!(
            replacement.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    assert!(checked_probe(address, Some(std::process::id()), false).is_ok());
    assert!(replacement.accept().is_ok());
}
