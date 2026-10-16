mod arguments;
mod askpass;
mod logging;
mod process;

#[cfg(unix)]
mod unix_process;

#[cfg(windows)]
mod windows_job;

use std::path::Path;

use ssh_forward_config::{Host, Settings, Tunnel};
use thiserror::Error;

pub use arguments::{check_local_port, openssh_arguments};
pub use logging::rotated_log_path;
pub use process::{OpenSshForward, SshExitReport};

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
    pub password: Option<&'a str>,
    pub known_hosts: Option<&'a Path>,
    pub log_path: Option<&'a Path>,
}

#[cfg(test)]
mod tests;
