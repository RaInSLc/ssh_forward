use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const STABLE_CONNECTION_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) use crate::runtime_support::{
    AppState, ForwardControl, StartTicket, SupervisorHealth, TunnelStatus, cleanup_forwards,
    describe_exit, now_unix_ms, retry_message, running_status, status, statuses_by_name,
    stop_all_forwards, wait_until_ready,
};

pub(crate) struct RuntimeStore<F> {
    entries: HashMap<String, RuntimeEntry<F>>,
    next_generation: u64,
}

struct RuntimeEntry<F> {
    desired: bool,
    attempt: u32,
    reconnect_count: u32,
    open_on_ready: bool,
    phase: RuntimePhase<F>,
}

enum RuntimePhase<F> {
    Starting {
        generation: u64,
        cancelled: Arc<AtomicBool>,
    },
    Running {
        generation: u64,
        forward: Option<F>,
        since: Instant,
        started_at_ms: u64,
        channel_warning: Option<String>,
    },
    Stopping {
        generation: u64,
    },
    Reconnecting {
        due: Instant,
        reason: String,
        alert: crate::retry::AlertKind,
    },
    Paused {
        reason: String,
        attempt: u32,
        alert: crate::retry::AlertKind,
    },
    Stopped(Option<String>),
    Error(String),
}

impl<F> RuntimeStore<F> {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            next_generation: 1,
        }
    }

    pub(crate) fn set_desired(&mut self, id: &str, desired: bool) {
        let entry = self
            .entries
            .entry(id.into())
            .or_insert_with(|| RuntimeEntry {
                desired,
                attempt: 0,
                reconnect_count: 0,
                open_on_ready: false,
                phase: RuntimePhase::Stopped(None),
            });
        entry.desired = desired;
        if !desired {
            if let RuntimePhase::Starting { cancelled, .. } = &entry.phase {
                cancelled.store(true, Ordering::Release);
            }
            if !matches!(
                entry.phase,
                RuntimePhase::Running { .. } | RuntimePhase::Stopping { .. }
            ) {
                entry.phase = RuntimePhase::Stopped(None);
                entry.attempt = 0;
                entry.reconnect_count = 0;
            }
        }
    }

    pub(crate) fn begin_start(
        &mut self,
        id: &str,
        set_desired: bool,
        request_open: bool,
    ) -> Option<StartTicket> {
        if set_desired {
            self.set_desired(id, true);
        }
        let entry = self
            .entries
            .entry(id.into())
            .or_insert_with(|| RuntimeEntry {
                desired: true,
                attempt: 0,
                reconnect_count: 0,
                open_on_ready: request_open,
                phase: RuntimePhase::Stopped(None),
            });
        if set_desired
            && matches!(
                entry.phase,
                RuntimePhase::Paused { .. } | RuntimePhase::Error(_) | RuntimePhase::Stopped(_)
            )
        {
            entry.attempt = 0;
            entry.reconnect_count = 0;
        }
        entry.open_on_ready |= request_open;
        if !entry.desired
            || matches!(
                entry.phase,
                RuntimePhase::Starting { .. }
                    | RuntimePhase::Running { .. }
                    | RuntimePhase::Stopping { .. }
            )
        {
            return None;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        entry.phase = RuntimePhase::Starting {
            generation,
            cancelled: Arc::clone(&cancelled),
        };
        Some(StartTicket {
            generation,
            cancelled,
        })
    }

    pub(crate) fn commit_start(
        &mut self,
        id: &str,
        ticket: &StartTicket,
        forward: F,
        now: Instant,
    ) -> Result<bool, F> {
        let Some(entry) = self.entries.get_mut(id) else {
            return Err(forward);
        };
        if entry.desired
            && matches!(&entry.phase, RuntimePhase::Starting { generation, .. } if *generation == ticket.generation)
        {
            entry.phase = RuntimePhase::Running {
                generation: ticket.generation,
                forward: Some(forward),
                since: now,
                started_at_ms: now_unix_ms(),
                channel_warning: None,
            };
            let open_browser = entry.open_on_ready;
            entry.open_on_ready = false;
            Ok(open_browser)
        } else {
            Err(forward)
        }
    }

    pub(crate) fn fail_start(
        &mut self,
        id: &str,
        ticket: &StartTicket,
        error: String,
        reconnect: bool,
        now: Instant,
    ) {
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        if !matches!(&entry.phase, RuntimePhase::Starting { generation, .. } if *generation == ticket.generation)
        {
            return;
        }
        schedule_or_error(id, entry, error, reconnect, now);
    }

    pub(crate) fn cancel_start(&mut self, id: &str, ticket: &StartTicket) {
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        if matches!(&entry.phase, RuntimePhase::Starting { generation, .. } if *generation == ticket.generation)
        {
            ticket.cancelled.store(true, Ordering::Release);
            entry.desired = false;
            entry.attempt = 0;
            entry.open_on_ready = false;
            entry.phase = RuntimePhase::Stopped(None);
        }
    }

    /// 配置变更导致自动启动/重连 ticket 过期时释放占位，但保留 desired=true 供按新配置重入队。
    pub(crate) fn requeue_start(&mut self, id: &str, ticket: &StartTicket) {
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        if matches!(&entry.phase, RuntimePhase::Starting { generation, .. } if *generation == ticket.generation)
        {
            ticket.cancelled.store(true, Ordering::Release);
            entry.phase = RuntimePhase::Stopped(None);
        }
    }

    pub(crate) fn fail_spawn(&mut self, id: &str, error: String, reconnect: bool, now: Instant) {
        let entry = self
            .entries
            .entry(id.into())
            .or_insert_with(|| RuntimeEntry {
                desired: true,
                attempt: 0,
                reconnect_count: 0,
                open_on_ready: false,
                phase: RuntimePhase::Stopped(None),
            });
        if matches!(
            entry.phase,
            RuntimePhase::Stopped(_) | RuntimePhase::Reconnecting { .. }
        ) {
            schedule_or_error(id, entry, error, reconnect, now);
        }
    }

    pub(crate) fn take_forward(&mut self, id: &str) -> Option<(u64, F)> {
        match self.entries.get_mut(id).map(|entry| &mut entry.phase) {
            Some(RuntimePhase::Running {
                generation,
                forward,
                ..
            }) => forward.take().map(|item| (*generation, item)),
            _ => None,
        }
    }

    pub(crate) fn running_ids(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| {
                matches!(
                    entry.phase,
                    RuntimePhase::Running {
                        forward: Some(_),
                        ..
                    }
                )
                .then_some(id.clone())
            })
            .collect()
    }

    pub(crate) fn all_ids(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_probe_with_warning(
        &mut self,
        id: &str,
        generation: u64,
        forward: F,
        result: Result<bool, String>,
        reason: String,
        channel_warning: Option<String>,
        reconnect: bool,
        now: Instant,
    ) -> Option<F> {
        let Some(entry) = self.entries.get_mut(id) else {
            return Some(forward);
        };
        let RuntimePhase::Running {
            generation: active_gen,
            forward: None,
            since,
            started_at_ms,
            ..
        } = entry.phase
        else {
            return Some(forward);
        };
        if active_gen != generation || !entry.desired {
            return Some(forward);
        }
        match result {
            Ok(true) => {
                if now.saturating_duration_since(since) >= STABLE_CONNECTION_WINDOW {
                    entry.attempt = 0;
                    entry.reconnect_count = 0;
                }
                entry.phase = RuntimePhase::Running {
                    generation: active_gen,
                    forward: Some(forward),
                    since,
                    started_at_ms,
                    channel_warning,
                };
                None
            }
            Ok(false) => {
                schedule_or_error(id, entry, reason, reconnect, now);
                None
            }
            Err(error) => {
                schedule_or_error(id, entry, error, reconnect, now);
                Some(forward)
            }
        }
    }

    pub(crate) fn due_retries(&self, now: Instant) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| match entry.phase {
                RuntimePhase::Reconnecting { due, .. } if entry.desired && due <= now => {
                    Some(id.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub(crate) fn cancel(&mut self, id: &str) -> (Option<u64>, Option<F>) {
        self.set_desired(id, false);
        let taken = self.take_forward(id);
        let mut stop_gen = None;
        if let Some(entry) = self.entries.get_mut(id) {
            if let Some((gen_id, _)) = &taken {
                stop_gen = Some(*gen_id);
                entry.phase = RuntimePhase::Stopping {
                    generation: *gen_id,
                };
            } else if !matches!(entry.phase, RuntimePhase::Stopping { .. }) {
                entry.phase = RuntimePhase::Stopped(None);
            }
        }
        (stop_gen, taken.map(|(_, forward)| forward))
    }

    pub(crate) fn finish_stop(&mut self, id: &str, generation: Option<u64>, error: Option<String>) {
        if let Some(entry) = self.entries.get_mut(id) {
            if let Some(stop_gen) = generation {
                if !matches!(entry.phase, RuntimePhase::Stopping { generation: current } if current == stop_gen)
                {
                    return;
                }
            } else if !matches!(entry.phase, RuntimePhase::Stopped(_)) {
                return;
            }
            entry.desired = false;
            entry.attempt = 0;
            entry.reconnect_count = 0;
            entry.open_on_ready = false;
            entry.phase = RuntimePhase::Stopped(error);
        }
    }

    pub(crate) fn status(&self, id: &str) -> Option<TunnelStatus> {
        self.entries.get(id).map(|entry| match &entry.phase {
            RuntimePhase::Starting { .. } => status("starting", None, None),
            RuntimePhase::Running {
                started_at_ms,
                channel_warning,
                ..
            } => running_status(
                *started_at_ms,
                entry.reconnect_count,
                channel_warning.clone(),
            ),
            RuntimePhase::Stopping { .. } => status("stopping", None, None),
            RuntimePhase::Reconnecting { due, reason, alert } => status(
                "reconnecting",
                Some(retry_message(reason, *due)),
                Some(alert.as_str().into()),
            ),
            RuntimePhase::Paused {
                reason,
                attempt,
                alert,
            } => status(
                "paused",
                Some(format!(
                    "自动重连已暂停：连续失败 {attempt} 次。\n{reason}\n请手动重试。"
                )),
                Some(alert.as_str().into()),
            ),
            RuntimePhase::Stopped(message) => status("stopped", message.clone(), None),
            RuntimePhase::Error(message) => status("error", Some(message.clone()), None),
        })
    }

    pub(crate) fn is_active(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|entry| {
            matches!(
                entry.phase,
                RuntimePhase::Starting { .. }
                    | RuntimePhase::Running { .. }
                    | RuntimePhase::Stopping { .. }
                    | RuntimePhase::Reconnecting { .. }
            )
        })
    }
    pub(crate) fn has_active(&self) -> bool {
        self.entries.keys().any(|id| self.is_active(id))
    }
    pub(crate) fn running(&self, id: &str) -> Option<&F> {
        match self.entries.get(id).map(|entry| &entry.phase) {
            Some(RuntimePhase::Running {
                forward: Some(value),
                ..
            }) => Some(value),
            _ => None,
        }
    }
    pub(crate) fn drain_running(&mut self) -> Vec<F> {
        self.entries
            .drain()
            .filter_map(|(_, entry)| match entry.phase {
                RuntimePhase::Running {
                    forward: Some(forward),
                    ..
                } => Some(forward),
                RuntimePhase::Starting { cancelled, .. } => {
                    cancelled.store(true, Ordering::Release);
                    None
                }
                _ => None,
            })
            .collect()
    }

    pub(crate) fn cancel_starting(&mut self) {
        for entry in self.entries.values_mut() {
            if let RuntimePhase::Starting { cancelled, .. } = &entry.phase {
                cancelled.store(true, Ordering::Release);
            }
        }
    }

    pub(crate) fn clear_inactive(&mut self) {
        self.entries.retain(|_, entry| {
            matches!(
                entry.phase,
                RuntimePhase::Starting { .. }
                    | RuntimePhase::Running { .. }
                    | RuntimePhase::Stopping { .. }
            )
        });
    }
}

fn schedule_or_error<F>(
    id: &str,
    entry: &mut RuntimeEntry<F>,
    error: String,
    reconnect: bool,
    now: Instant,
) {
    if entry.desired && reconnect {
        entry.attempt = entry.attempt.saturating_add(1);
        let permanent = crate::retry::classify_error(&error) == crate::retry::ErrorClass::Permanent;
        let alert = crate::retry::alert_kind(&error);
        if permanent || entry.attempt >= crate::retry::MAX_CONSECUTIVE_FAILURES {
            entry.phase = RuntimePhase::Paused {
                reason: error,
                attempt: entry.attempt,
                alert,
            };
        } else {
            entry.reconnect_count = entry.reconnect_count.saturating_add(1);
            entry.phase = RuntimePhase::Reconnecting {
                due: now + crate::retry::retry_delay(id, entry.attempt),
                reason: error,
                alert,
            };
        }
    } else {
        entry.phase = RuntimePhase::Error(error);
    }
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
