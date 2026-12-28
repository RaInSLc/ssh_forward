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
        preferences_path: std::path::PathBuf::new(),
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

fn automatic() -> Config {
    Config {
        hosts: vec![host("a", true), host("b", true)],
        tunnels: vec![tunnel("one", "b", true, true)],
        ..Config::default()
    }
}

#[test]
fn dispatched_request_does_not_cross_an_epoch_or_stop_barrier() {
    let state = test_state();
    let config = automatic();
    *state.approved_auto_start.lock().unwrap() = Some((1, approved_auto_start_map(&config)));
    initialize_auto_start_from(&state, &config, 1, 1);
    let request = state.pending_starts.lock().unwrap().pop_front().unwrap();
    assert!(request.is_current(&state));
    state.auto_start_epoch.store(2, Ordering::Release);
    assert!(!request.is_current(&state));
    let mut current = request.clone();
    current.epoch = 2;
    assert!(!request.same_request(&current));
    assert!(start_by_id_verified(&state, request).is_err());
    assert!(!state.runtime.lock().unwrap().has_active());
    state.stop_epoch.fetch_add(1, Ordering::AcqRel);
    assert!(!current.is_current(&state));
    initialize_auto_start_from(&state, &config, 2, 1);
    assert!(state.pending_starts.lock().unwrap().is_empty());
}

#[test]
fn reconnect_uses_manual_instance_route_even_when_auto_approval_is_stale() {
    let state = test_state();
    let mut config = automatic();
    *state.approved_auto_start.lock().unwrap() = Some((1, approved_auto_start_map(&config)));
    config.settings.connect_timeout_seconds = 19;
    config.tunnels[0].local.port = 12340;
    let latest = ActiveTunnelMeta::from_tunnel_in_config(&config.tunnels[0], &config);
    let mut runtime = state.runtime.lock().unwrap();
    let ticket = runtime.claim("one", StartSource::Manual).unwrap();
    runtime.set_meta("one", latest.clone());
    runtime.fail_start(
        "one",
        &ticket,
        "temporary".into(),
        true,
        Instant::now() - Duration::from_secs(5),
    );
    let source = runtime.retry_source("one").unwrap();
    drop(runtime);
    start_due_retries(&state, 1);
    start_due_retries(&state, 1);
    let mut queue = state.pending_starts.lock().unwrap();
    assert_eq!(queue.len(), 1);
    let queued = queue.pop_front().unwrap();
    assert_eq!(queued.source, source);
    assert_eq!(queued.meta, latest);
}

#[test]
fn process_restart_requires_matching_path_policy_and_both_hops() {
    let mut state = test_state();
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("current.json");
    state.preferences_path = dir.join("preferences.json");
    let mut config = automatic();
    config.hosts[0].id = uuid::Uuid::new_v4().to_string();
    config.hosts[0].hostname = "jump.test".into();
    config.hosts[1].id = uuid::Uuid::new_v4().to_string();
    config.hosts[1].jump_host_id = Some(config.hosts[0].id.clone());
    config.tunnels[0].id = uuid::Uuid::new_v4().to_string();
    config.tunnels[0].host_id = config.hosts[1].id.clone();
    ssh_forward_config::save(&path, &config).unwrap();
    assert!(crate::authorization::on_launch(&state, &path, &config).is_empty());
    let mut before = config.clone();
    before.tunnels[0].auto_start = false;
    crate::authorization::track_edit(&state, &path, &before, &config);
    assert_eq!(
        crate::authorization::on_launch(&state, &path, &config).len(),
        1
    );
    assert!(crate::authorization::on_launch(&state, &dir.join("other.json"), &config).is_empty());
    for index in [0, 1] {
        let mut changed = config.clone();
        changed.hosts[index].port = 98;
        assert!(crate::authorization::on_launch(&state, &path, &changed).is_empty());
        let mut unrelated = changed.clone();
        unrelated.hosts.push(host("other", true));
        crate::authorization::track_edit(&state, &path, &changed, &unrelated);
        assert!(crate::authorization::on_launch(&state, &path, &unrelated).is_empty());
    }
    config.settings.host_key_policy = ssh_forward_config::HostKeyPolicy::Strict;
    assert!(crate::authorization::on_launch(&state, &path, &config).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}
