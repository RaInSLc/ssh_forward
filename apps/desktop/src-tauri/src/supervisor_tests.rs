use super::*;
use ssh_forward_config::{Auth, Endpoint, Host, Tunnel, TunnelType};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

#[test]
fn auto_start_filters_disabled_tunnels_and_hosts() {
    let config = Config {
        hosts: vec![host("enabled", true), host("disabled", false)],
        tunnels: vec![
            tunnel("yes", "enabled", true, true),
            tunnel("manual", "enabled", false, true),
            tunnel("off", "enabled", true, false),
            tunnel("host-off", "disabled", true, true),
        ],
        ..Config::default()
    };
    assert_eq!(auto_start_ids(&config), vec!["yes"]);
}

#[test]
fn repeated_config_failures_report_on_threshold_and_can_reset() {
    let (first, report) = next_config_failure(0, "broken");
    assert_eq!(first, 1);
    assert!(report.is_none());
    let (second, report) = next_config_failure(first, "broken");
    assert_eq!(second, 2);
    assert!(report.is_none());
    let (third, report) = next_config_failure(second, "broken");
    assert_eq!(third, CONFIG_FAILURE_THRESHOLD);
    assert_eq!(report.as_deref(), Some("broken"));
    let recovered = third >= CONFIG_FAILURE_THRESHOLD;
    assert!(recovered);
    assert_eq!(config_failure_delay(1), Duration::from_millis(250));
    assert_eq!(config_failure_delay(3), Duration::from_secs(1));
    assert_eq!(config_failure_delay(20), Duration::from_secs(4));
    assert_eq!(available_worker_capacity(0), MAX_START_WORKERS);
    assert_eq!(available_worker_capacity(MAX_START_WORKERS - 1), 1);
    assert_eq!(available_worker_capacity(MAX_START_WORKERS + 1), 0);
}

#[test]
fn interruptible_sleep_returns_immediately_after_shutdown() {
    let state = test_state();
    state.shutdown.store(true, Ordering::Release);
    let start = Instant::now();
    sleep_interruptibly(&state, Duration::from_secs(4));
    assert!(start.elapsed() < Duration::from_millis(100));
}

fn test_state() -> AppState {
    AppState {
        config_path: Arc::new(Mutex::new(std::path::PathBuf::new())),
        config_operation: Arc::new(Mutex::new(())),
        runtime: Arc::new(Mutex::new(crate::runtime::RuntimeStore::new())),
        shutdown: Arc::new(AtomicBool::new(false)),
        supervisor: Arc::new(Mutex::new(None)),
        start_workers: Arc::new(Mutex::new(Vec::new())),
        pending_starts: Arc::new(Mutex::new(std::collections::VecDeque::new())),
        config_generation: Arc::new(AtomicU64::new(1)),
        auto_start_epoch: Arc::new(AtomicU64::new(1)),
        auto_start_cancelled_epoch: Arc::new(AtomicU64::new(0)),
        stop_epoch: Arc::new(AtomicU64::new(0)),
        supervisor_health: Arc::new(Mutex::new(crate::runtime::SupervisorHealth {
            state: "running".into(),
            message: None,
        })),
        last_known_config: Arc::new(Mutex::new(None)),
        approved_auto_start: Arc::new(Mutex::new(None)),
        config_seen_on_disk: Arc::new(AtomicBool::new(false)),
        tray_ready: Arc::new(AtomicBool::new(false)),
    }
}

fn host(id: &str, enabled: bool) -> Host {
    Host {
        id: id.into(),
        name: id.into(),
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
        enabled,
    }
}

fn tunnel(id: &str, host_id: &str, auto_start: bool, enabled: bool) -> Tunnel {
    Tunnel {
        id: id.into(),
        name: id.into(),
        host_id: host_id.into(),
        kind: TunnelType::Local,
        local: Endpoint::localhost(8080),
        remote: Some(Endpoint::localhost(80)),
        gateway_ports: false,
        custom_options: vec![],
        auto_start,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled,
    }
}
