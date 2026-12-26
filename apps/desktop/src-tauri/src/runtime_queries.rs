use std::{sync::atomic::Ordering, time::Instant};

use super::{
    RuntimeEntry, RuntimePhase, RuntimeStore, TunnelStatus, retry_message, running_status, status,
};

impl<F> RuntimeStore<F> {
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

    pub(crate) fn set_meta(&mut self, id: &str, meta: super::ActiveTunnelMeta) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.meta = Some(meta);
        }
    }

    pub(crate) fn meta(&self, id: &str) -> Option<&super::ActiveTunnelMeta> {
        self.entries.get(id).and_then(|entry| entry.meta.as_ref())
    }

    pub(crate) fn active_entries(&self) -> Vec<(&str, &super::ActiveTunnelMeta)> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| {
                self.is_active(id)
                    .then_some(entry.meta.as_ref())
                    .flatten()
                    .map(|meta| (id.as_str(), meta))
            })
            .collect()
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

pub(super) fn schedule_or_error<F>(
    id: &str,
    entry: &mut RuntimeEntry<F>,
    error: String,
    reconnect: bool,
    stage: crate::retry::ErrorStage,
    now: Instant,
) {
    if entry.desired && reconnect {
        entry.attempt = entry.attempt.saturating_add(1);
        let permanent = crate::retry::classify_error_for_stage(&error, stage)
            == crate::retry::ErrorClass::Permanent;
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
