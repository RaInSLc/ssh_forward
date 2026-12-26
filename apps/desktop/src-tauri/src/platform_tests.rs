use super::{check_netstat_ownership, ensure_openable_url, local_browser_url};
use ssh_forward_config::{Endpoint, Tunnel, TunnelType};

fn tunnel(host: &str) -> Tunnel {
    Tunnel {
        id: "id".into(),
        name: "web".into(),
        host_id: "host".into(),
        kind: TunnelType::Local,
        local: Endpoint {
            host: host.into(),
            port: 8080,
        },
        remote: Some(Endpoint::localhost(80)),
        gateway_ports: false,
        custom_options: vec![],
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    }
}

#[test]
fn browser_urls_are_restricted() {
    assert!(ensure_openable_url("https://127.0.0.1").is_ok());
    assert!(ensure_openable_url("HTTP://127.0.0.1").is_ok());
    assert!(ensure_openable_url("file:///tmp/a").is_err());
    assert!(ensure_openable_url("javascript://127.0.0.1").is_err());
    assert!(ensure_openable_url("127.0.0.1:8080").is_err());
    assert!(local_browser_url(&tunnel("127.0.0.1")).is_ok());
    assert!(local_browser_url(&tunnel("0.0.0.0")).is_err());
}

#[test]
fn browser_url_formats_ipv6_loopback() {
    assert_eq!(
        local_browser_url(&tunnel("::1")).unwrap(),
        "http://[::1]:8080"
    );
    assert_eq!(
        local_browser_url(&tunnel("localhost")).unwrap(),
        "http://localhost:8080"
    );
    assert_eq!(
        local_browser_url(&tunnel("[::1]")).unwrap(),
        "http://[::1]:8080"
    );
}

#[test]
fn browser_url_appends_access_path() {
    let mut value = tunnel("127.0.0.1");
    value.browser_path = Some("0bf9b742cb".into());
    assert_eq!(
        local_browser_url(&value).unwrap(),
        "http://127.0.0.1:8080/0bf9b742cb"
    );

    value.browser_path = Some("http://127.0.0.1:37938/0bf9b742cb".into());
    assert_eq!(
        local_browser_url(&value).unwrap(),
        "http://127.0.0.1:8080/0bf9b742cb"
    );

    value.browser_path = Some("https://example.test:8443/panel".into());
    assert_eq!(
        local_browser_url(&value).unwrap(),
        "https://127.0.0.1:8080/panel"
    );
}

#[test]
fn browser_url_rejects_unsupported_access_scheme_and_non_local_tunnels() {
    let mut value = tunnel("127.0.0.1");
    value.browser_path = Some("javascript://alert".into());
    assert!(local_browser_url(&value).is_err());

    value.browser_path = None;
    value.kind = TunnelType::Dynamic;
    assert!(local_browser_url(&value).is_err());

    value.kind = TunnelType::Remote;
    assert!(local_browser_url(&value).is_err());
}

#[test]
fn netstat_ownership_checks_conflicts_and_owner_records() {
    let v4: Vec<std::net::SocketAddr> = vec!["127.0.0.1:8080".parse().unwrap()];
    let v6: Vec<std::net::SocketAddr> = vec!["[::1]:8080".parse().unwrap()];
    let all = [v4[0], v6[0]];
    let sample = "\
  TCP    127.0.0.1:8080         0.0.0.0:0              LISTENING       4321
  TCP    [::1]:8080             [::]:0                 LISTENING       1234
";
    assert!(
        check_netstat_ownership(sample, &all, 1234)
            .unwrap_err()
            .contains("4321")
    );
    assert!(check_netstat_ownership(sample, &all, 4321).is_err());
    let reuse = "  TCP [::1]:8080 [::]:0 LISTENING 1234\n  TCP [::1]:8080 [::]:0 LISTENING 4321\n";
    assert!(
        check_netstat_ownership(reuse, &v6, 1234)
            .unwrap_err()
            .contains("4321")
    );
    let missing = "  TCP 0.0.0.0:9090 0.0.0.0:0 LISTENING 1234\n";
    assert!(
        check_netstat_ownership(missing, &v4, 1234)
            .unwrap_err()
            .contains("未在系统监听表中确认")
    );
    let merged = "\
  TCP    127.0.0.1:8080         0.0.0.0:0              LISTENING       1234
  TCP    [::1]:8080             [::]:0                 LISTENING       1234
";
    assert!(check_netstat_ownership(merged, &all, 1234).is_ok());
    let wildcard = "  TCP 0.0.0.0:8080 0.0.0.0:0 LISTENING 1234\n";
    assert!(check_netstat_ownership(wildcard, &v4, 1234).is_ok());
    // 不允许 IPv4 通配监听跨地址族满足 IPv6 目标，也不允许具体回环反向满足通配目标。
    assert!(check_netstat_ownership(wildcard, &v6, 1234).is_err());
    let any_v4: Vec<std::net::SocketAddr> = vec!["0.0.0.0:8080".parse().unwrap()];
    let loopback_only = "  TCP 127.0.0.1:8080 0.0.0.0:0 LISTENING 1234\n";
    assert!(check_netstat_ownership(loopback_only, &any_v4, 1234).is_err());
}

#[cfg(windows)]
#[test]
fn dpapi_produces_a_user_scoped_ciphertext() {
    let encrypted = super::protect_password("test-password-123").unwrap();
    assert_ne!(encrypted, "test-password-123");
    assert!(!encrypted.is_empty());
}
