mod arguments;
mod askpass;
mod connection;
pub mod files;
mod forward_failure;
mod jump;
#[cfg(windows)]
mod jump_meter;
mod logging;
mod process;
mod sftp;

#[cfg(unix)]
mod unix_process;

#[cfg(windows)]
mod windows_job;

use std::path::Path;

use ssh_forward_config::{Host, Settings, Tunnel};
use thiserror::Error;

pub use arguments::check_local_port;
pub use connection::{ConnectionSpec, interactive_ssh_arguments};
pub use forward_failure::ForwardFailure;
#[cfg(windows)]
pub use jump_meter::DirectTransport;
pub use logging::rotated_log_path;
pub use process::{OpenSshForward, SshExitReport};
#[cfg(windows)]
pub use windows_job::ScopedProcessJob;

#[cfg(unix)]
pub type ProcessGroup = libc::pid_t;

#[cfg(unix)]
pub fn configure_process(command: &mut std::process::Command) {
    unix_process::configure(command);
}

#[cfg(unix)]
pub fn process_group(child: &std::process::Child) -> Option<libc::pid_t> {
    unix_process::process_group(child)
}

#[cfg(unix)]
pub fn terminate_process(
    child: &mut std::process::Child,
    process_group: Option<ProcessGroup>,
) -> std::io::Result<()> {
    unix_process::terminate(child, process_group)
}

#[derive(Debug, Error)]
pub enum SshError {
    #[error("local address {address} is already in use or cannot be bound: {source}")]
    LocalPortUnavailable {
        address: String,
        source: std::io::Error,
    },
    #[error("cannot start OpenSSH: {0}")]
    Start(#[source] std::io::Error),
}

/// All inputs required to start one OpenSSH forwarding process.
pub struct ForwardSpec<'a> {
    pub settings: &'a Settings,
    pub host: &'a Host,
    pub tunnel: &'a Tunnel,
    pub jump_host: Option<&'a Host>,
    pub known_hosts: Option<&'a Path>,
    pub log_path: Option<&'a Path>,
}

pub fn dispatch_ssh_helper() {
    jump::dispatch();
    askpass::dispatch();
}

#[cfg(test)]
mod tests;
