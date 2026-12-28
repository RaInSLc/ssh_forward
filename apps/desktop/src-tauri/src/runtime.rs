use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const STABLE_CONNECTION_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) use self::queries::{
    ActiveInstance, ActiveTunnelMeta, HostHopSummary, format_host_port,
};
pub(crate) use crate::runtime_support::{
    AppState, ForwardControl, StartTicket, StopSignal, SupervisorHealth, TunnelStatus,
    cleanup_forwards, describe_exit, new_stop_signal, notify_stop_signal, now_unix_ms,
    retry_message, running_status, status, statuses_by_id, statuses_by_name, stop_all_forwards,
    wait_stop_signal, wait_until_ready,
};

pub(crate) struct RuntimeStore<F> {
    entries: HashMap<String, RuntimeEntry<F>>,
    next_generation: u64,
}

struct RuntimeEntry<F> {
    desired: bool,
    initial_auto: bool,
    source: Option<crate::orchestration::StartSource>,
    attempt: u32,
    reconnect_count: u32,
    open_on_ready: bool,
    meta: Option<ActiveTunnelMeta>,
    records: Option<crate::trust::Records>,
    phase: RuntimePhase<F>,
}

enum RuntimePhase<F> {
    Starting {
        generation: u64,
        cancelled: Arc<AtomicBool>,
        handshake: Option<Box<starts::Handshake<F>>>,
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
        done: StopSignal,
    },
    Reconnecting {
        generation: u64,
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
                initial_auto: false,
                source: None,
                attempt: 0,
                reconnect_count: 0,
                open_on_ready: false,
                meta: None,
                records: None,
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
                initial_auto: false,
                source: None,
                attempt: 0,
                reconnect_count: 0,
                open_on_ready: false,
                meta: None,
                records: None,
                phase: RuntimePhase::Stopped(None),
            });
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
        if set_desired
            && matches!(
                entry.phase,
                RuntimePhase::Paused { .. } | RuntimePhase::Error(_) | RuntimePhase::Stopped(_)
            )
        {
            entry.attempt = 0;
            entry.reconnect_count = 0;
        }
        entry.records = None;
        entry.open_on_ready |= request_open;
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        entry.phase = RuntimePhase::Starting {
            generation,
            cancelled: Arc::clone(&cancelled),
            handshake: None,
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
            entry.initial_auto = false;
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
        let next_gen = self.next_generation;
        self.next_generation += 1;
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        if !matches!(&entry.phase, RuntimePhase::Starting { generation, .. } if *generation == ticket.generation)
        {
            return;
        }
        schedule_or_error(
            id,
            entry,
            next_gen,
            error,
            reconnect,
            crate::retry::ErrorStage::Startup,
            now,
        );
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

    pub(crate) fn fail_spawn(&mut self, id: &str, error: String, reconnect: bool, now: Instant) {
        let next_gen = self.next_generation;
        self.next_generation += 1;
        let entry = self
            .entries
            .entry(id.into())
            .or_insert_with(|| RuntimeEntry {
                desired: true,
                initial_auto: false,
                source: None,
                attempt: 0,
                reconnect_count: 0,
                open_on_ready: false,
                meta: None,
                records: None,
                phase: RuntimePhase::Stopped(None),
            });
        if matches!(
            entry.phase,
            RuntimePhase::Stopped(_) | RuntimePhase::Reconnecting { .. }
        ) {
            schedule_or_error(
                id,
                entry,
                next_gen,
                error,
                reconnect,
                crate::retry::ErrorStage::Startup,
                now,
            );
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
                let next_gen = self.next_generation;
                self.next_generation += 1;
                let entry = self.entries.get_mut(id).expect("entry checked");
                schedule_or_error(
                    id,
                    entry,
                    next_gen,
                    reason,
                    reconnect,
                    crate::retry::ErrorStage::Running,
                    now,
                );
                None
            }
            Err(error) => {
                let next_gen = self.next_generation;
                self.next_generation += 1;
                let entry = self.entries.get_mut(id).expect("entry checked");
                schedule_or_error(
                    id,
                    entry,
                    next_gen,
                    error,
                    reconnect,
                    crate::retry::ErrorStage::Running,
                    now,
                );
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

    pub(crate) fn cancel(&mut self, id: &str) -> (Option<u64>, Option<F>, Option<StopSignal>) {
        self.set_desired(id, false);
        let taken = self.take_forward(id);
        let Some(entry) = self.entries.get_mut(id) else {
            return (None, None, None);
        };
        if let Some((gen_id, forward)) = taken {
            entry.phase = RuntimePhase::Stopping {
                generation: gen_id,
                done: new_stop_signal(),
            };
            return (Some(gen_id), Some(forward), None);
        }
        match &entry.phase {
            RuntimePhase::Running {
                generation,
                forward: None,
                ..
            } => {
                let (gen_id, signal) = (*generation, new_stop_signal());
                entry.phase = RuntimePhase::Stopping {
                    generation: gen_id,
                    done: Arc::clone(&signal),
                };
                (Some(gen_id), None, Some(signal))
            }
            RuntimePhase::Stopping { generation, done } => {
                (Some(*generation), None, Some(Arc::clone(done)))
            }
            _ => {
                entry.phase = RuntimePhase::Stopped(None);
                (None, None, None)
            }
        }
    }

    pub(crate) fn finish_stop(&mut self, id: &str, generation: Option<u64>, error: Option<String>) {
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        let signal = match (&entry.phase, generation) {
            (
                RuntimePhase::Stopping {
                    generation: cur,
                    done,
                },
                Some(stop_gen),
            ) if *cur == stop_gen => Some(Arc::clone(done)),
            (
                RuntimePhase::Running {
                    generation: cur, ..
                },
                Some(stop_gen),
            ) if *cur == stop_gen && !entry.desired => None,
            (RuntimePhase::Stopped(_), None) => None,
            _ => return,
        };
        entry.desired = false;
        entry.attempt = 0;
        entry.reconnect_count = 0;
        entry.open_on_ready = false;
        entry.phase = RuntimePhase::Stopped(error);
        if let Some(signal) = signal {
            notify_stop_signal(&signal);
        }
    }
}

#[path = "runtime_starts.rs"]
mod starts;

#[path = "runtime_queries.rs"]
mod queries;
use queries::schedule_or_error;

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "runtime_ownership_tests.rs"]
mod ownership_tests;
