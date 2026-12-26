use std::net::TcpListener;

use ssh_forward_config::{Tunnel, TunnelType};

use crate::{SshError, connection::endpoint};

pub fn check_local_port(tunnel: &Tunnel) -> Result<(), SshError> {
    if tunnel.kind == TunnelType::Remote {
        return Ok(());
    }
    let address = endpoint(&tunnel.local.host, tunnel.local.port);
    TcpListener::bind(&address)
        .map(drop)
        .map_err(|source| SshError::LocalPortUnavailable { address, source })
}

pub(crate) fn forward_arguments(tunnel: &Tunnel) -> Vec<String> {
    let mut arguments = vec![
        "-v".into(),
        "-N".into(),
        "-o".into(),
        "ExitOnForwardFailure=yes".into(),
    ];
    if tunnel.gateway_ports {
        arguments.push("-g".into());
    }
    let local = endpoint(&tunnel.local.host, tunnel.local.port);
    match tunnel.kind {
        TunnelType::Local => {
            if let Some(remote) = &tunnel.remote {
                let target = endpoint(&remote.host, remote.port);
                arguments.extend(["-L".into(), format!("{local}:{target}")]);
            }
        }
        TunnelType::Dynamic => arguments.extend(["-D".into(), local]),
        TunnelType::Remote => {
            if let Some(remote) = &tunnel.remote {
                let target = endpoint(&remote.host, remote.port);
                arguments.extend(["-R".into(), format!("{target}:{local}")]);
            }
        }
    }
    arguments
}
