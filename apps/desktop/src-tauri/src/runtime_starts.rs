use super::{RuntimePhase, RuntimeStore, StartTicket};
use crate::orchestration::{PendingStart, StartSource};
use std::sync::{Arc, Mutex, atomic::Ordering};

pub(super) struct Handshake<F> {
    request: PendingStart,
    live: Arc<Mutex<Option<F>>>,
}

impl<F> Drop for Handshake<F> {
    fn drop(&mut self) {
        // Dropping this exact generation closes its SSH process tree even if its
        // worker is asleep or waiting to reacquire the configuration lock.
        let handle = self.live.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(handle);
    }
}

impl<F> RuntimeStore<F> {
    pub(crate) fn watch_handshake(
        &mut self,
        ticket: &StartTicket,
        request: &PendingStart,
    ) -> Option<Arc<Mutex<Option<F>>>> {
        if !self.owns_start(&request.id, ticket) {
            return None;
        }
        let RuntimePhase::Starting { handshake, .. } =
            &mut self.entries.get_mut(&request.id)?.phase
        else {
            return None;
        };
        if handshake.is_some() {
            return None;
        }
        let live = Arc::new(Mutex::new(None));
        *handshake = Some(Box::new(Handshake {
            request: request.clone(),
            live: live.clone(),
        }));
        Some(live)
    }

    pub(crate) fn revoke_stale_starts(
        &mut self,
        config: Result<&ssh_forward_config::Config, &str>,
        generation: u64,
        epoch: u64,
    ) {
        for entry in self.entries.values_mut() {
            let RuntimePhase::Starting {
                handshake: Some(handshake),
                cancelled,
                ..
            } = &entry.phase
            else {
                continue;
            };
            let verdict = config
                .map_err(str::to_owned)
                .and_then(|c| handshake.request.authorize(c, generation, epoch));
            if let Err(reason) = verdict {
                cancelled.store(true, Ordering::Release);
                entry.desired = false;
                entry.open_on_ready = false;
                entry.phase = RuntimePhase::Paused {
                    attempt: 0,
                    alert: crate::retry::alert_kind(&reason),
                    reason,
                };
            }
        }
    }

    pub(crate) fn revoke_initial_starts(&mut self) {
        let ids: Vec<_> = self
            .entries
            .iter()
            .filter(|(id, entry)| {
                self.accepts(id, StartSource::AutoStart)
                    || (entry.initial_auto
                        && entry.desired
                        && matches!(
                            entry.phase,
                            RuntimePhase::Starting { .. } | RuntimePhase::Reconnecting { .. }
                        ))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(RuntimePhase::Starting { cancelled, .. }) =
                self.entries.get(&id).map(|entry| &entry.phase)
            {
                cancelled.store(true, Ordering::Release);
            }
            self.pause_for_review(&id, "已撤销自启授权，可手动启动".into());
        }
    }

    pub(crate) fn reserve_auto(&mut self, id: &str) -> bool {
        // A manual start or individual stop can precede the supervisor's first tick.
        if self.entries.contains_key(id) {
            return false;
        }
        self.set_desired(id, true);
        true
    }

    pub(crate) fn retry_source(&self, id: &str) -> Option<StartSource> {
        let entry = self.entries.get(id)?;
        match &entry.phase {
            RuntimePhase::Reconnecting { generation, .. } if entry.desired => {
                Some(StartSource::Reconnect {
                    generation: *generation,
                    initial_auto: entry.initial_auto,
                })
            }
            _ => None,
        }
    }

    pub(crate) fn accepts(&self, id: &str, source: StartSource) -> bool {
        match source {
            StartSource::Manual => true,
            StartSource::AutoStart => self.entries.get(id).is_some_and(|entry| {
                entry.desired
                    && entry.meta.is_none()
                    && matches!(entry.phase, RuntimePhase::Stopped(None))
            }),
            StartSource::Reconnect { .. } => self.retry_source(id) == Some(source),
        }
    }

    pub(crate) fn claim(&mut self, id: &str, source: StartSource) -> Option<StartTicket> {
        if !self.accepts(id, source) {
            return None;
        }
        let manual = source == StartSource::Manual;
        let ticket =
            self.begin_start(id, manual, !matches!(source, StartSource::Reconnect { .. }))?;
        let entry = self.entries.get_mut(id)?;
        entry.initial_auto = source.needs_auto_start();
        entry.source = Some(source);
        if manual {
            entry.attempt = 0;
            entry.reconnect_count = 0;
        }
        Some(ticket)
    }

    pub(crate) fn owns_start(&self, id: &str, ticket: &StartTicket) -> bool {
        !ticket.cancelled()
            && self.entries.get(id).is_some_and(|entry| {
                entry.desired
                    && matches!(entry.phase, RuntimePhase::Starting { generation, .. }
                if generation == ticket.generation)
            })
    }

    pub(crate) fn reject_pending(&mut self, id: &str, source: StartSource, reason: String) {
        if source != StartSource::Manual && self.accepts(id, source) {
            self.pause_for_review(id, reason);
        }
    }

    pub(crate) fn reject_ticket(&mut self, id: &str, ticket: &StartTicket, reason: String) {
        if self.owns_start(id, ticket) {
            self.cancel_start(id, ticket);
            self.pause_for_review(id, reason);
        }
    }

    fn pause_for_review(&mut self, id: &str, reason: String) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.desired = false;
            entry.open_on_ready = false;
            entry.phase = RuntimePhase::Paused {
                attempt: 0,
                alert: crate::retry::alert_kind(&reason),
                reason,
            };
        }
    }

    pub(crate) fn origin(&self, id: &str) -> Option<&'static str> {
        let entry = self.entries.get(id)?;
        if matches!(entry.phase, RuntimePhase::Reconnecting { .. }) {
            return Some(if entry.initial_auto {
                "自启重试"
            } else {
                "断线重连"
            });
        }
        Some(match entry.source? {
            StartSource::AutoStart => "自动启动",
            StartSource::Manual => "手动启动",
            StartSource::Reconnect {
                initial_auto: true, ..
            } => "自启重试",
            StartSource::Reconnect { .. } => "自动重连",
        })
    }

    pub(crate) fn running_mut(&mut self, id: &str, expected: Option<u64>) -> Option<&mut F> {
        match &mut self.entries.get_mut(id)?.phase {
            RuntimePhase::Running {
                generation,
                forward,
                ..
            } if expected.is_none_or(|value| value == *generation) => forward.as_mut(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn rejected_request_pauses_instead_of_rebasing_its_authorization() {
        let mut store = RuntimeStore::<()>::new();
        assert!(store.reserve_auto("id"));
        let ticket = store.claim("id", StartSource::AutoStart).unwrap();
        store.reject_ticket("id", &ticket, "配置已变化".into());
        assert!(ticket.cancelled());
        assert_eq!(store.status("id").unwrap().state, "paused");
        assert!(!store.reserve_auto("id"));
        assert!(store.claim("id", StartSource::AutoStart).is_none());
        assert!(store.claim("id", StartSource::Manual).is_some());
    }

    #[test]
    fn revoking_startup_preserves_established_tunnels_and_manual_starts() {
        let mut store = RuntimeStore::<()>::new();
        for id in ["queued", "starting", "running", "retry"] {
            assert!(store.reserve_auto(id));
        }
        let manual = store.claim("manual", StartSource::Manual).unwrap();
        let active = store.claim("running", StartSource::AutoStart).unwrap();
        store
            .commit_start("running", &active, (), Instant::now())
            .unwrap();
        let pending = store.claim("starting", StartSource::AutoStart).unwrap();
        let retry = store.claim("retry", StartSource::AutoStart).unwrap();
        store.fail_start("retry", &retry, "timeout".into(), true, Instant::now());
        assert!(store.retry_source("retry").unwrap().needs_auto_start());
        store.revoke_initial_starts();
        assert!(pending.cancelled());
        assert!(store.owns_start("manual", &manual));
        assert!(store.running("running").is_some());
        for id in ["queued", "starting", "retry"] {
            assert_eq!(store.status(id).unwrap().state, "paused");
            assert!(!store.accepts(id, StartSource::AutoStart));
        }
        assert!(store.claim("queued", StartSource::Manual).is_some());
    }

    #[test]
    fn individual_stop_before_first_poll_vetoes_old_auto_start() {
        let mut runtime = RuntimeStore::<()>::new();
        runtime.cancel("id");
        assert!(!runtime.reserve_auto("id"));
        assert!(runtime.claim("id", StartSource::AutoStart).is_none());
    }

    #[test]
    fn late_auto_and_retry_cannot_stop_or_pause_a_manual_successor() {
        let mut runtime = RuntimeStore::<()>::new();
        assert!(runtime.reserve_auto("id"));
        let first = runtime.claim("id", StartSource::AutoStart).unwrap();
        runtime.fail_start("id", &first, "timeout".into(), true, Instant::now());
        let retry = runtime.retry_source("id").unwrap();
        assert!(retry.needs_auto_start());
        let manual = runtime.claim("id", StartSource::Manual).unwrap();
        for stale in [StartSource::AutoStart, retry] {
            runtime.reject_pending("id", stale, "old job".into());
            assert!(runtime.claim("id", stale).is_none());
        }
        assert!(runtime.owns_start("id", &manual));
        runtime
            .commit_start("id", &manual, (), Instant::now())
            .unwrap();
        runtime.reject_ticket("id", &first, "late".into());
        assert!(runtime.running_mut("id", Some(manual.generation)).is_some());
        runtime.cancel("id");
    }

    #[test]
    fn recheck_pauses_only_the_due_retry_generation() {
        let mut runtime = RuntimeStore::<()>::new();
        let ticket = runtime.claim("id", StartSource::Manual).unwrap();
        runtime.fail_start("id", &ticket, "timeout".into(), true, Instant::now());
        let source = runtime.retry_source("id").unwrap();
        assert!(!source.needs_auto_start());
        runtime.reject_pending("id", source, "策略已变化".into());
        assert!(
            runtime
                .due_retries(Instant::now() + Duration::from_secs(120))
                .is_empty()
        );
        let status = runtime.status("id").unwrap();
        assert_eq!(status.state, "paused");
        assert!(status.message.unwrap().contains("策略已变化"));
    }
}
