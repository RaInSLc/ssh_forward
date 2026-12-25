use std::collections::HashMap;

use serde::Serialize;
use ssh_forward_config::{Config, load};
use ssh_forward_core::known_hosts_path;

use crate::{
    platform::platform_name,
    runtime::{AppState, SupervisorHealth, TunnelStatus, statuses_by_name},
    supervisor,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    path: String,
    version: String,
    platform: String,
    supports_password_auth: bool,
    known_hosts_path: String,
    pub(crate) config: Config,
    statuses: HashMap<String, TunnelStatus>,
    supervisor: SupervisorHealth,
    scheduler: supervisor::SchedulerStatus,
    stop_epoch: u64,
}

pub(crate) fn load_snapshot(state: &AppState) -> Result<Snapshot, String> {
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = load(&path).map_err(|error| error.to_string())?;
    let statuses = state
        .runtime
        .lock()
        .map_err(|_| "Tunnel 运行时锁不可用")
        .map(|runtime| statuses_by_name(&runtime, &config))?;
    let supervisor = state
        .supervisor_health
        .lock()
        .map_err(|_| "Supervisor 状态锁不可用")?
        .clone();
    let scheduler = supervisor::scheduler_status(state);
    let stop_epoch = state.stop_epoch.load(std::sync::atomic::Ordering::Acquire);
    Ok(Snapshot {
        path: path.display().to_string(),
        version: env!("CARGO_PKG_VERSION").into(),
        platform: platform_name().into(),
        supports_password_auth: cfg!(windows),
        known_hosts_path: known_hosts_path(&path).display().to_string(),
        config,
        statuses,
        supervisor,
        scheduler,
        stop_epoch,
    })
}
