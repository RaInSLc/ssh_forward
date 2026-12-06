use std::net::TcpListener;

use ssh_forward_config::{AuthType, TunnelType};

use crate::{ForwardSpec, SshError};

fn bracket_ipv6(host: &str) -> String {
    let host = host.trim();
    if host.starts_with('[') && host.ends_with(']') {
        host.to_owned()
    } else if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

fn endpoint(host: &str, port: u16) -> String {
    format!("{}:{port}", bracket_ipv6(host))
}

pub fn check_local_port(tunnel: &ssh_forward_config::Tunnel) -> Result<(), SshError> {
    if tunnel.kind == TunnelType::Remote {
        return Ok(());
    }
    let address = endpoint(&tunnel.local.host, tunnel.local.port);
    TcpListener::bind(&address)
        .map(drop)
        .map_err(|source| SshError::LocalPortUnavailable { address, source })
}

pub fn openssh_arguments(spec: &ForwardSpec<'_>) -> Vec<String> {
    let settings = spec.settings;
    let host = spec.host;
    let tunnel = spec.tunnel;
    let mut arguments = vec![
        "-N".into(),
        "-o".into(),
        "ExitOnForwardFailure=yes".into(),
        "-o".into(),
        format!("ConnectTimeout={}", settings.connect_timeout_seconds),
        "-o".into(),
        format!(
            "StrictHostKeyChecking={}",
            settings.host_key_policy.openssh_value()
        ),
        "-o".into(),
        format!(
            "ServerAliveInterval={}",
            settings.server_alive_interval_seconds
        ),
        "-o".into(),
        format!("ServerAliveCountMax={}", settings.server_alive_count_max),
        "-o".into(),
        format!(
            "TCPKeepAlive={}",
            if settings.tcp_keep_alive { "yes" } else { "no" }
        ),
    ];

    if let Some(path) = spec.known_hosts {
        arguments.extend([
            "-o".into(),
            format!("UserKnownHostsFile={}", path.display()),
        ]);
    }
    if host.auth.kind == AuthType::Password {
        arguments.extend([
            "-o".into(),
            "PreferredAuthentications=keyboard-interactive,password".into(),
            "-o".into(),
            "PubkeyAuthentication=no".into(),
            "-o".into(),
            "NumberOfPasswordPrompts=1".into(),
        ]);
    }
    if host.compression.unwrap_or(settings.compression) {
        arguments.push("-C".into());
    }
    if tunnel.gateway_ports {
        arguments.push("-g".into());
    }
    if host.identities_only.unwrap_or(false)
        || (host.auth.kind == AuthType::PrivateKey && host.identities_only != Some(false))
    {
        arguments.extend(["-o".into(), "IdentitiesOnly=yes".into()]);
    }
    if let Some(cert) = &host.certificate_file
        && !cert.trim().is_empty()
    {
        arguments.extend(["-o".into(), format!("CertificateFile={cert}")]);
    }
    if let Some(proxy_command) = &host.proxy_command
        && !proxy_command.trim().is_empty()
    {
        arguments.extend(["-o".into(), format!("ProxyCommand={proxy_command}")]);
    }
    if let Some(jump) = spec.jump_host {
        arguments.extend([
            "-J".into(),
            format!(
                "{}@{}:{}",
                jump.username,
                bracket_ipv6(&jump.hostname),
                jump.port
            ),
        ]);
    }

    // OpenSSH uses the first value for duplicate options, so built-ins stay before custom values.
    for option in host
        .custom_options
        .iter()
        .chain(tunnel.custom_options.iter())
    {
        let option = option.trim();
        if !option.is_empty() {
            arguments.extend(["-o".into(), option.to_owned()]);
        }
    }

    arguments.extend(["-p".into(), host.port.to_string()]);
    match tunnel.kind {
        TunnelType::Local => {
            if let Some(remote) = &tunnel.remote {
                arguments.extend([
                    "-L".into(),
                    format!(
                        "{}:{}",
                        endpoint(&tunnel.local.host, tunnel.local.port),
                        endpoint(&remote.host, remote.port)
                    ),
                ]);
            }
        }
        TunnelType::Dynamic => {
            arguments.extend(["-D".into(), endpoint(&tunnel.local.host, tunnel.local.port)])
        }
        TunnelType::Remote => {
            if let Some(remote) = &tunnel.remote {
                arguments.extend([
                    "-R".into(),
                    format!(
                        "{}:{}",
                        endpoint(&remote.host, remote.port),
                        endpoint(&tunnel.local.host, tunnel.local.port)
                    ),
                ]);
            }
        }
    }

    if host.auth.kind == AuthType::PrivateKey
        && let Some(private_key) = &host.auth.private_key
    {
        arguments.extend(["-i".into(), private_key.clone()]);
    }
    arguments.push("--".into());
    arguments.push(format!(
        "{}@{}",
        host.username,
        bracket_ipv6(&host.hostname)
    ));
    arguments
}
