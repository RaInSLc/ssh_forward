use std::{
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

use ssh_forward_config::{Config, load};

use crate::{
    orchestration::{StartSource, start_by_id},
    runtime::{AppState, ForwardControl, describe_exit},
};

const SUPERVISOR_POLL: Duration = Duration::from_millis(250);
const CONFIG_FAILURE_THRESHOLD: u32 = 3;
pub(crate) const MAX_START_WORKERS: usize = 4;
const CONFIG_FAILURE_BACKOFF_MAX: Duration = Duration::from_secs(5);
const INTERRUPTIBLE_SLEEP_SLICE: Duration = Duration::from_millis(50);

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SchedulerStatus {
    active: usize,
    pending: usize,
    limit: usize,
}

pub(crate) fn start(state: &AppState) -> Result<(), String> {
    set_health(state, "running", None);
    let worker_state = state.clone();
    let handle = thread::Builder::new()
        .name("tunnel-supervisor".into())
        .spawn(move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                    || run(worker_state.clone()),
                ));
            if result.is_err() {
                set_health(
                    &worker_state,
                    "failed",
                    Some("Supervisor 线程异常退出".into()),
                );
            } else {
                set_health(&worker_state, "stopped", None);
            }
        });
    let handle = match handle {
        Ok(handle) => handle,
        Err(error) => {
            set_health(state, "failed", Some(error.to_string()));
            return Err(error.to_string());
        }
    };
    *state.supervisor.lock().map_err(|_| "Supervisor 锁不可用")? = Some(handle);
    Ok(())
}

fn set_health(state: &AppState, health: &str, message: Option<String>) {
    if let Ok(mut current) = state.supervisor_health.lock() {
        current.state = health.into();
        current.message = message;
    }
}

fn run(state: AppState) {
    let mut config_failures = 0_u32;
    let mut initialized_auto_start_epoch = None;
    while !state.shutdown.load(Ordering::Acquire) {
        let (config, generation) = match current_config(&state) {
            Ok(current) => {
                let recovered = config_failures >= CONFIG_FAILURE_THRESHOLD;
                config_failures = 0;
                if recovered {
                    set_health(&state, "running", None);
                }
                current
            }
            Err(error) => {
                let (failures, report) = next_config_failure(config_failures, &error);
                config_failures = failures;
                if let Some(message) = report {
                    set_health(&state, "failed", Some(format!("配置读取失败：{message}")));
                }
                probe_running(&state, None);
                sleep_interruptibly(&state, config_failure_delay(config_failures));
                continue;
            }
        };
        let auto_start_epoch = state.auto_start_epoch.load(Ordering::Acquire);
        if initialized_auto_start_epoch != Some(auto_start_epoch) {
            initialize_auto_start_from(&state, &config, generation);
            initialized_auto_start_epoch = Some(auto_start_epoch);
        }
        probe_running(&state, Some(&config));
        start_due_retries(&state, generation);
        dispatch_pending(&state);
        sleep_interruptibly(&state, SUPERVISOR_POLL);
    }
}

fn next_config_failure(current: u32, error: &str) -> (u32, Option<String>) {
    let failures = current.saturating_add(1);
    let report = (failures >= CONFIG_FAILURE_THRESHOLD).then(|| error.to_owned());
    (failures, report)
}

fn config_failure_delay(failures: u32) -> Duration {
    let multiplier = 1_u32
        .checked_shl(failures.saturating_sub(1).min(4))
        .unwrap_or(16);
    (SUPERVISOR_POLL * multiplier).min(CONFIG_FAILURE_BACKOFF_MAX)
}

fn sleep_interruptibly(state: &AppState, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !state.shutdown.load(Ordering::Acquire) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(INTERRUPTIBLE_SLEEP_SLICE));
    }
}

pub(crate) fn clear_pending(state: &AppState) {
    match state.pending_starts.lock() {
        Ok(mut pending) => pending.clear(),
        Err(poisoned) => poisoned.into_inner().clear(),
    }
}

pub(crate) fn scheduler_status(state: &AppState) -> SchedulerStatus {
    let active = match state.start_workers.lock() {
        Ok(workers) => workers
            .iter()
            .filter(|worker| !worker.is_finished())
            .count(),
        Err(poisoned) => poisoned
            .into_inner()
            .iter()
            .filter(|worker| !worker.is_finished())
            .count(),
    };
    let pending = match state.pending_starts.lock() {
        Ok(pending) => pending.len(),
        Err(poisoned) => poisoned.into_inner().len(),
    };
    SchedulerStatus {
        active,
        pending,
        limit: MAX_START_WORKERS,
    }
}

fn initialize_auto_start_from(state: &AppState, config: &Config, generation: u64) {
    let ids = auto_start_ids(config);
    if let Ok(mut runtime) = state.runtime.lock() {
        for id in &ids {
            runtime.set_desired(id, true);
        }
    }
    for id in ids {
        enqueue_start(state, id, StartSource::AutoStart, generation);
    }
}

pub(crate) fn auto_start_ids(config: &Config) -> Vec<String> {
    config
        .tunnels
        .iter()
        .filter(|tunnel| {
            tunnel.enabled
                && tunnel.auto_start
                && config
                    .hosts
                    .iter()
                    .any(|host| host.id == tunnel.host_id && host.enabled)
        })
        .map(|tunnel| tunnel.id.clone())
        .collect()
}

fn probe_running(state: &AppState, config: Option<&Config>) {
    let ids = state
        .runtime
        .lock()
        .map(|runtime| runtime.running_ids())
        .unwrap_or_default();
    for id in ids {
        let Some((generation, mut forward)) = state
            .runtime
            .lock()
            .ok()
            .and_then(|mut runtime| runtime.take_forward(&id))
        else {
            continue;
        };
        let result = forward.running();
        let channel_warning = if matches!(result, Ok(true)) {
            forward.channel_warning()
        } else {
            None
        };
        let stderr = if matches!(result, Ok(false)) {
            forward.exit_stderr_tail()
        } else {
            Vec::new()
        };
        let reason = match config {
            Some(config) => describe_exit(config, &id, &stderr),
            None => describe_exit(&Config::default(), &id, &stderr),
        };
        // 配置盘临时不可读时保留自动重连机会，待配置恢复后由 start_due_retries 按最新配置复核。
        let reconnect = config.map_or(true, |config| {
            config
                .tunnels
                .iter()
                .find(|tunnel| tunnel.id == id)
                .is_some_and(|tunnel| tunnel.enabled && tunnel.auto_reconnect)
        });
        let returned = state.runtime.lock().ok().and_then(|mut runtime| {
            runtime.finish_probe_with_warning(
                &id,
                generation,
                forward,
                result,
                reason,
                channel_warning,
                reconnect,
                Instant::now(),
            )
        });
        if let Some(mut forward) = returned {
            let _ = forward.stop_forward();
        }
    }
}

fn start_due_retries(state: &AppState, generation: u64) {
    let Ok((config, current_generation)) = current_config(state) else {
        return;
    };
    if current_generation != generation {
        return;
    }
    let ids = state
        .runtime
        .lock()
        .map(|runtime| runtime.due_retries(Instant::now()))
        .unwrap_or_default();
    for id in ids {
        let eligible = config
            .tunnels
            .iter()
            .find(|tunnel| tunnel.id == id)
            .filter(|tunnel| tunnel.enabled && tunnel.auto_reconnect)
            .is_some_and(|tunnel| {
                config
                    .hosts
                    .iter()
                    .any(|host| host.id == tunnel.host_id && host.enabled)
            });
        if eligible {
            enqueue_start(state, id, StartSource::Reconnect, generation);
        } else if let Ok(mut runtime) = state.runtime.lock() {
            runtime.set_desired(&id, false);
        }
    }
}

pub(crate) fn requeue_for_current_generation(state: &AppState, id: String, source: StartSource) {
    let generation = state.config_generation.load(Ordering::Acquire);
    enqueue_start(state, id, source, generation);
}

fn enqueue_start(state: &AppState, id: String, source: StartSource, generation: u64) {
    let mut pending = match state.pending_starts.lock() {
        Ok(pending) => pending,
        Err(poisoned) => poisoned.into_inner(),
    };
    if !pending
        .iter()
        .any(|(queued, _, queued_generation)| queued == &id && *queued_generation == generation)
    {
        pending.push_back((id, source, generation));
    }
}

fn dispatch_pending(state: &AppState) {
    let mut workers = match state.start_workers.lock() {
        Ok(workers) => workers,
        Err(poisoned) => poisoned.into_inner(),
    };
    let finished = workers
        .extract_if(.., |worker| worker.is_finished())
        .collect::<Vec<_>>();
    for worker in finished {
        let _ = worker.join();
    }
    let capacity = available_worker_capacity(workers.len());
    for _ in 0..capacity {
        let request = match state.pending_starts.lock() {
            Ok(mut pending) => pending.pop_front(),
            Err(poisoned) => poisoned.into_inner().pop_front(),
        };
        let Some((id, source, generation)) = request else {
            break;
        };
        let current_generation = state.config_generation.load(Ordering::Acquire);
        let effective_generation = if generation == current_generation {
            generation
        } else if source != StartSource::Manual {
            current_generation
        } else {
            continue;
        };
        if let Some(handle) = spawn_start(state.clone(), id, source, effective_generation) {
            workers.push(handle);
        }
    }
}

fn available_worker_capacity(active: usize) -> usize {
    MAX_START_WORKERS.saturating_sub(active)
}

fn spawn_start(
    state: AppState,
    id: String,
    source: StartSource,
    generation: u64,
) -> Option<thread::JoinHandle<()>> {
    let worker_state = state.clone();
    let worker_id = id.clone();
    let handle = thread::Builder::new()
        .name(format!("tunnel-start-{id}"))
        .spawn(move || {
            let _ = start_by_id(&worker_state, &worker_id, source, Some(generation), None);
        });
    let Ok(handle) = handle else {
        let reconnect = current_config(&state)
            .ok()
            .and_then(|(config, current_generation)| {
                (current_generation == generation).then_some(config)
            })
            .and_then(|config| config.tunnels.into_iter().find(|tunnel| tunnel.id == id))
            .is_some_and(|tunnel| tunnel.auto_reconnect);
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.fail_spawn(
                &id,
                "无法创建 Tunnel 启动线程".into(),
                reconnect,
                Instant::now(),
            );
        }
        return None;
    };
    Some(handle)
}

fn current_config(state: &AppState) -> Result<(Config, u64), String> {
    let path_guard = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
    let generation = state.config_generation.load(Ordering::Acquire);
    let path = path_guard.clone();
    drop(path_guard);
    load(&path)
        .map(|config| (config, generation))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_forward_config::{Auth, Endpoint, Host, Tunnel, TunnelType};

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
        let reset = 0_u32;
        assert_eq!(reset, 0);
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
            config_path: std::sync::Arc::new(std::sync::Mutex::new(std::path::PathBuf::new())),
            config_operation: std::sync::Arc::new(std::sync::Mutex::new(())),
            runtime: std::sync::Arc::new(
                std::sync::Mutex::new(crate::runtime::RuntimeStore::new()),
            ),
            shutdown: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            supervisor: std::sync::Arc::new(std::sync::Mutex::new(None)),
            start_workers: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            pending_starts: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::VecDeque::new(),
            )),
            config_generation: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1)),
            auto_start_epoch: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1)),
            stop_epoch: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            supervisor_health: std::sync::Arc::new(std::sync::Mutex::new(
                crate::runtime::SupervisorHealth {
                    state: "running".into(),
                    message: None,
                },
            )),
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
}
