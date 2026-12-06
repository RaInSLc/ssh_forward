use super::*;
use ssh_forward_config::{Config, Endpoint, Tunnel, TunnelType};
use std::time::Duration;

#[derive(Debug)]
struct FakeForward {
    running: bool,
    stop_error: Option<String>,
    stopped: bool,
}

impl ForwardControl for FakeForward {
    fn running(&mut self) -> Result<bool, String> {
        Ok(self.running)
    }
    fn stop_forward(&mut self) -> Result<(), String> {
        self.stopped = true;
        self.stop_error.clone().map_or(Ok(()), Err)
    }
    fn exit_stderr_tail(&mut self) -> Vec<String> {
        vec![]
    }
}

fn fake() -> FakeForward {
    FakeForward {
        running: true,
        stop_error: None,
        stopped: false,
    }
}

fn tunnel(id: &str, name: &str) -> Tunnel {
    Tunnel {
        id: id.into(),
        name: name.into(),
        host_id: "host".into(),
        kind: TunnelType::Local,
        local: Endpoint::localhost(8080),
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

fn started(store: &mut RuntimeStore<FakeForward>, id: &str) -> StartTicket {
    store.begin_start(id, true, false).unwrap()
}

#[test]
fn concurrent_start_gets_one_atomic_placeholder() {
    let mut store = RuntimeStore::<FakeForward>::new();
    assert!(store.begin_start("id", true, false).is_some());
    assert!(store.begin_start("id", true, false).is_none());
    assert_eq!(store.status("id").unwrap().state, "starting");
}

#[test]
fn manual_stop_suppresses_starting_and_retry() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    assert!(store.cancel("id").is_none());
    assert!(ticket.cancelled());
    store.fail_start("id", &ticket, "failed".into(), true, Instant::now());
    assert!(
        store
            .due_retries(Instant::now() + Duration::from_secs(60))
            .is_empty()
    );
    assert_eq!(store.status("id").unwrap().state, "stopped");
}

#[test]
fn failed_desired_start_becomes_due_retry() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    let now = Instant::now();
    store.fail_start("id", &ticket, "network down".into(), true, now);
    assert_eq!(store.status("id").unwrap().state, "reconnecting");
    assert!(store.due_retries(now).is_empty());
    assert_eq!(store.due_retries(now + Duration::from_secs(2)), vec!["id"]);
}

#[test]
fn permanent_failure_pauses_immediately() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    store.fail_start(
        "id",
        &ticket,
        "Permission denied (publickey).".into(),
        true,
        Instant::now(),
    );
    let status = store.status("id").unwrap();
    assert_eq!(status.state, "paused");
    assert!(status.message.unwrap().contains("连续失败 1 次"));
    assert!(!store.is_active("id"));
}

#[test]
fn eighth_transient_failure_pauses_until_manual_start() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let mut now = Instant::now();
    let mut ticket = started(&mut store, "id");
    for attempt in 1..=crate::retry::MAX_CONSECUTIVE_FAILURES {
        store.fail_start("id", &ticket, "Connection refused".into(), true, now);
        if attempt < crate::retry::MAX_CONSECUTIVE_FAILURES {
            assert_eq!(store.status("id").unwrap().state, "reconnecting");
            now += Duration::from_secs(31);
            assert_eq!(store.due_retries(now), vec!["id"]);
            ticket = store.begin_start("id", false, false).unwrap();
        }
    }
    assert_eq!(store.status("id").unwrap().state, "paused");
    assert!(store.due_retries(now + Duration::from_secs(60)).is_empty());

    let manual = store.begin_start("id", true, false).unwrap();
    assert!(store.commit_start("id", &manual, fake(), now).is_ok());
    assert_eq!(store.status("id").unwrap().state, "running");
}

#[test]
fn stopping_paused_tunnel_clears_desired_and_sets_stopped() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    store.fail_start(
        "id",
        &ticket,
        "Host key verification failed".into(),
        true,
        Instant::now(),
    );
    assert_eq!(store.status("id").unwrap().state, "paused");
    assert!(store.cancel("id").is_none());
    assert_eq!(store.status("id").unwrap().state, "stopped");
    assert!(store.begin_start("id", false, false).is_none());
}

#[test]
fn running_tunnel_is_stopping_until_process_termination_finishes() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    store
        .commit_start("id", &ticket, fake(), Instant::now())
        .unwrap();
    let forward = store.cancel("id").unwrap();
    assert_eq!(store.status("id").unwrap().state, "stopping");
    assert!(store.is_active("id"));
    assert!(store.begin_start("id", true, false).is_none());
    drop(forward);
    store.finish_stop("id", None);
    assert_eq!(store.status("id").unwrap().state, "stopped");
}

#[test]
fn short_lived_connection_keeps_retry_attempt() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let first = started(&mut store, "id");
    let now = Instant::now();
    store.fail_start("id", &first, "failed".into(), true, now);
    let retry = store.begin_start("id", false, false).unwrap();
    store.commit_start("id", &retry, fake(), now).unwrap();
    let mut exited = store.take_forward("id").unwrap();
    exited.running = false;
    store.finish_probe("id", exited, Ok(false), "again".into(), true, now);
    assert!(
        store
            .due_retries(now + crate::retry::retry_delay("id", 2))
            .contains(&"id".into())
    );
}

#[test]
fn stable_connection_resets_retry_attempt() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let first = started(&mut store, "id");
    let now = Instant::now();
    store.fail_start("id", &first, "failed".into(), true, now);
    let retry = store.begin_start("id", false, false).unwrap();
    store.commit_start("id", &retry, fake(), now).unwrap();
    let forward = store.take_forward("id").unwrap();
    store.finish_probe(
        "id",
        forward,
        Ok(true),
        String::new(),
        true,
        now + STABLE_CONNECTION_WINDOW,
    );
    let mut exited = store.take_forward("id").unwrap();
    exited.running = false;
    store.finish_probe(
        "id",
        exited,
        Ok(false),
        "again".into(),
        true,
        now + STABLE_CONNECTION_WINDOW,
    );
    assert!(
        store
            .due_retries(now + STABLE_CONNECTION_WINDOW + crate::retry::retry_delay("id", 1))
            .contains(&"id".into())
    );
}

#[test]
fn first_success_consumes_browser_open_request() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let first = store.begin_start("id", true, true).unwrap();
    store.fail_start("id", &first, "failed".into(), true, Instant::now());
    let retry = store.begin_start("id", false, false).unwrap();
    assert!(
        store
            .commit_start("id", &retry, fake(), Instant::now())
            .unwrap()
    );
    let forward = store.take_forward("id").unwrap();
    store.finish_probe(
        "id",
        forward,
        Ok(false),
        "again".into(),
        true,
        Instant::now(),
    );
    let reconnect = store.begin_start("id", false, false).unwrap();
    assert!(
        !store
            .commit_start("id", &reconnect, fake(), Instant::now())
            .unwrap()
    );
}

#[test]
fn statuses_are_projected_by_current_name_from_stable_id() {
    let mut store = RuntimeStore::new();
    let ticket = started(&mut store, "stable-id");
    store
        .commit_start("stable-id", &ticket, fake(), Instant::now())
        .unwrap();
    let mut config = Config::default();
    config.tunnels.push(tunnel("stable-id", "renamed"));
    let statuses = statuses_by_name(&store, &config);
    assert_eq!(statuses.get("renamed").unwrap().state, "running");
    assert!(!statuses.contains_key("stable-id"));
}

#[test]
fn readiness_rejects_early_exit_without_real_ssh() {
    let mut forward = fake();
    forward.running = false;
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    let error = wait_until_ready(&mut forward, &tunnel("id", "test"), 1, &ticket).unwrap_err();
    assert!(error.contains("就绪前退出"));
}

/// 反向转发的监听端在远端，本机无从探测；判定依据是「进程仍存活」。
/// 该隧道在本机 8080 并未监听，若误用本地探测逻辑会一直判未就绪。
#[test]
fn readiness_accepts_live_remote_forward_without_a_local_listener() {
    let mut forward = fake();
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    let mut reverse = tunnel("id", "reverse");
    reverse.kind = TunnelType::Remote;
    reverse.local = Endpoint::localhost(8080);
    reverse.remote = Some(Endpoint {
        host: "0.0.0.0".into(),
        port: 9090,
    });
    wait_until_ready(&mut forward, &reverse, 1, &ticket).unwrap();
}

/// 远端绑定失败（端口被占用、GatewayPorts 被禁）时，OpenSSH 因
/// ExitOnForwardFailure=yes 必然退出，因此必须立即报错而不是空等窗口。
#[test]
fn readiness_reports_remote_bind_failure_from_process_exit() {
    let mut forward = fake();
    forward.running = false;
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    let mut reverse = tunnel("id", "reverse");
    reverse.kind = TunnelType::Remote;
    let error = wait_until_ready(&mut forward, &reverse, 1, &ticket).unwrap_err();
    assert!(error.contains("就绪前退出"));
}

#[test]
fn cleanup_cancels_starting_generations() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    assert!(store.drain_running().is_empty());
    assert!(ticket.cancelled());
    assert!(!store.has_active());
}

#[test]
fn cancel_starting_marks_all_start_tickets() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let first = started(&mut store, "first");
    let second = started(&mut store, "second");
    store.cancel_starting();
    assert!(first.cancelled());
    assert!(second.cancelled());
}

#[test]
fn cancel_start_only_affects_matching_generation() {
    let mut store = RuntimeStore::<FakeForward>::new();
    let ticket = started(&mut store, "id");
    let mut other = RuntimeStore::<FakeForward>::new();
    let _ = started(&mut other, "dummy");
    let unrelated = started(&mut other, "id");
    store.cancel_start("id", &unrelated);
    assert_eq!(store.status("id").unwrap().state, "starting");
    assert!(!ticket.cancelled());
    store.cancel_start("id", &ticket);
    assert!(ticket.cancelled());
    assert_eq!(store.status("id").unwrap().state, "stopped");
}

#[test]
fn spawn_failure_is_visible_and_can_retry() {
    let mut store = RuntimeStore::<FakeForward>::new();
    store.set_desired("id", true);
    let now = Instant::now();
    store.fail_spawn("id", "thread unavailable".into(), true, now);
    assert_eq!(store.status("id").unwrap().state, "reconnecting");
    assert!(
        store
            .due_retries(now + Duration::from_secs(2))
            .contains(&"id".into())
    );
}

#[test]
fn clearing_inactive_removes_old_configuration_statuses() {
    let mut store = RuntimeStore::<FakeForward>::new();
    store.set_desired("old", false);
    store.clear_inactive();
    assert!(store.status("old").is_none());
}
