use std::{
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

use ssh_forward_config::Config;

use crate::{
    orchestration::{StartSource, start_by_id_verified},
    runtime::{ActiveTunnelMeta, AppState, ForwardControl, describe_exit},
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
        let (config, generation, auto_start_epoch) = match current_config(&state) {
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
        if initialized_auto_start_epoch != Some(auto_start_epoch)
            && state.auto_start_epoch.load(Ordering::Acquire) == auto_start_epoch
        {
            if state.auto_start_cancelled_epoch.load(Ordering::Acquire) != auto_start_epoch {
                initialize_auto_start_from(&state, &config, generation, auto_start_epoch);
            }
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

pub(crate) fn approved_auto_start_map(
    config: &Config,
) -> std::collections::HashMap<String, ActiveTunnelMeta> {
    let ids: std::collections::HashSet<String> = auto_start_ids(config).into_iter().collect();
    config
        .tunnels
        .iter()
        .filter(|tunnel| ids.contains(&tunnel.id))
        .map(|tunnel| {
            (
                tunnel.id.clone(),
                ActiveTunnelMeta::from_tunnel_in_config(tunnel, config),
            )
        })
        .collect()
}

fn initialize_auto_start_from(state: &AppState, config: &Config, generation: u64, epoch: u64) {
    let stop_epoch = state.stop_epoch.load(Ordering::Acquire);
    let entries: Vec<(String, ActiveTunnelMeta)> = {
        let mut guard = state
            .approved_auto_start
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let map = match guard.as_ref() {
            Some((approved_epoch, map)) if *approved_epoch == epoch => map.clone(),
            _ => {
                let map = approved_auto_start_map(config);
                *guard = Some((epoch, map.clone()));
                map
            }
        };
        map.into_iter().collect()
    };
    if let Ok(mut runtime) = state.runtime.lock() {
        for (id, _) in &entries {
            runtime.set_desired(id, true);
        }
    }
    for (id, meta) in entries {
        enqueue_start(
            state,
            id,
            StartSource::AutoStart,
            generation,
            stop_epoch,
            Some(meta),
        );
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
        let reconnect = config.is_none_or(|config| {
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
            let error = forward.stop_forward().err();
            if let Ok(mut runtime) = state.runtime.lock() {
                runtime.finish_stop(&id, Some(generation), error);
            }
        }
    }
}

fn start_due_retries(state: &AppState, generation: u64) {
    let Ok((config, current_generation, _)) = current_config(state) else {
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
            let stop_epoch = state.stop_epoch.load(Ordering::Acquire);
            enqueue_start(
                state,
                id,
                StartSource::Reconnect,
                generation,
                stop_epoch,
                None,
            );
        } else if let Ok(mut runtime) = state.runtime.lock() {
            runtime.set_desired(&id, false);
        }
    }
}

pub(crate) fn requeue_for_current_generation(
    state: &AppState,
    id: String,
    source: StartSource,
    expected_meta: Option<ActiveTunnelMeta>,
) {
    let generation = state.config_generation.load(Ordering::Acquire);
    let stop_epoch = state.stop_epoch.load(Ordering::Acquire);
    let meta = expected_meta.or_else(|| approved_meta_for(state, &id));
    if source == StartSource::AutoStart && meta.is_none() {
        return;
    }
    enqueue_start(state, id, source, generation, stop_epoch, meta);
}

fn approved_meta_for(state: &AppState, id: &str) -> Option<ActiveTunnelMeta> {
    let current_epoch = state.auto_start_epoch.load(Ordering::Acquire);
    state.approved_auto_start.lock().ok().and_then(|guard| {
        guard
            .as_ref()
            .filter(|(epoch, _)| *epoch == current_epoch)
            .and_then(|(_, map)| map.get(id).cloned())
    })
}

fn enqueue_start(
    state: &AppState,
    id: String,
    source: StartSource,
    generation: u64,
    stop_epoch: u64,
    expected_meta: Option<ActiveTunnelMeta>,
) {
    let mut pending = match state.pending_starts.lock() {
        Ok(pending) => pending,
        Err(poisoned) => poisoned.into_inner(),
    };
    if !pending
        .iter()
        .any(|(queued, _, queued_generation, queued_stop, _)| {
            queued == &id && *queued_generation == generation && *queued_stop == stop_epoch
        })
    {
        pending.push_back((id, source, generation, stop_epoch, expected_meta));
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
        let Some((id, source, generation, stop_epoch, expected_meta)) = request else {
            break;
        };
        if state.stop_epoch.load(Ordering::Acquire) != stop_epoch {
            continue;
        }
        let current_generation = state.config_generation.load(Ordering::Acquire);
        let effective_generation = if generation == current_generation {
            generation
        } else if source != StartSource::Manual {
            current_generation
        } else {
            continue;
        };
        let meta = expected_meta.or_else(|| approved_meta_for(state, &id));
        if source == StartSource::AutoStart && meta.is_none() {
            continue;
        }
        if let Some(handle) = spawn_start(
            state.clone(),
            id,
            source,
            effective_generation,
            stop_epoch,
            meta,
        ) {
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
    stop_epoch: u64,
    expected_meta: Option<ActiveTunnelMeta>,
) -> Option<thread::JoinHandle<()>> {
    let worker_state = state.clone();
    let worker_id = id.clone();
    let handle = thread::Builder::new()
        .name(format!("tunnel-start-{id}"))
        .spawn(move || {
            let _ = start_by_id_verified(
                &worker_state,
                &worker_id,
                source,
                Some(generation),
                Some(stop_epoch),
                expected_meta.as_ref(),
            );
        });
    let Ok(handle) = handle else {
        let reconnect = current_config(&state)
            .ok()
            .and_then(|(config, current_generation, _)| {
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

fn current_config(state: &AppState) -> Result<(Config, u64, u64), String> {
    crate::snapshot::load_active_config_snapshot(state)
        .map(|(_, config, generation, epoch)| (config, generation, epoch))
}

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
