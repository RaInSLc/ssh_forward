use std::path::Path;

use anyhow::{Result, anyhow};
use ssh_forward_config::{Config, load, sanitize_for_sharing, validate};
use ssh_forward_core::{
    AuthInput, HostDraft, RuntimePaths, TunnelDraft, remove_host, remove_tunnel, start_tunnel,
    upsert_host, upsert_tunnel,
};

use crate::{
    cli::{Cli, Command, ConfigCommand, HostCommand, TunnelCommand},
    lifecycle::wait_for_forward,
};

fn runtime_paths_for(
    config: &Config,
    config_path: &Path,
    tunnel_name: &str,
) -> Result<RuntimePaths> {
    let tunnel = config
        .tunnels
        .iter()
        .find(|tunnel| tunnel.name == tunnel_name)
        .ok_or_else(|| anyhow!("未找到 Tunnel '{tunnel_name}'"))?;
    Ok(RuntimePaths::for_tunnel(config_path, &tunnel.id))
}

pub fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Config {
            command: ConfigCommand::Path,
        } => println!("{}", cli.config.display()),
        Command::Config {
            command: ConfigCommand::Validate,
        } => {
            if !cli.config.exists() {
                return Err(anyhow!("配置文件不存在: {}", cli.config.display()));
            }
            let config = load(&cli.config)?;
            validate(&config)?;
            println!("Configuration is valid: {}", cli.config.display());
        }
        Command::Config {
            command: ConfigCommand::Show,
        } => {
            let config = sanitize_for_sharing(&load(&cli.config)?);
            println!("{}", serde_json::to_string_pretty(&config)?);
        }
        Command::Host {
            command: HostCommand::List,
        } => {
            let config = load(&cli.config)?;
            println!("NAME\tHOST\tUSER\tPORT\tAUTH");
            for host in config.hosts {
                println!(
                    "{}\t{}\t{}\t{}\t{:?}",
                    host.name, host.hostname, host.username, host.port, host.auth.kind
                );
            }
        }
        Command::Host {
            command: HostCommand::Add(arguments),
        } => {
            let auth = match arguments.key {
                Some(path) => AuthInput::PrivateKey { path },
                None => AuthInput::SshAgent,
            };
            let host = upsert_host(
                &cli.config,
                None,
                HostDraft {
                    name: arguments.name,
                    hostname: arguments.host,
                    port: arguments.port,
                    username: arguments.user,
                    auth,
                    jump_host_id: None,
                    proxy_command: None,
                    identities_only: None,
                    certificate_file: None,
                    compression: None,
                    custom_options: Vec::new(),
                    enabled: true,
                },
            )?;
            println!("Added host '{}' ({})", host.name, host.id);
        }
        Command::Host {
            command: HostCommand::Remove { name },
        } => {
            remove_host(&cli.config, &name)?;
            println!("Removed host '{name}'");
        }
        Command::Tunnel {
            command: TunnelCommand::List,
        } => list_tunnels(load(&cli.config)?),
        Command::Tunnel {
            command: TunnelCommand::Add(arguments),
        } => {
            let kind = arguments.kind.into_tunnel_type();
            let remote = match kind {
                ssh_forward_config::TunnelType::Dynamic => None,
                _ => Some(arguments.remote.ok_or_else(|| {
                    anyhow!(
                        "--type {} 需要 --remote（{}）",
                        match kind {
                            ssh_forward_config::TunnelType::Remote => "remote",
                            _ => "local",
                        },
                        arguments.kind.remote_description()
                    )
                })?),
            };
            let tunnel = upsert_tunnel(
                &cli.config,
                None,
                TunnelDraft {
                    name: arguments.name,
                    host_name: arguments.host,
                    kind,
                    local: arguments.local,
                    remote,
                    gateway_ports: false,
                    custom_options: Vec::new(),
                    auto_start: false,
                    auto_reconnect: true,
                    auto_open_browser: false,
                    browser_path: arguments.browser_path,
                    enabled: true,
                },
            )?;
            println!("Added tunnel '{}' ({})", tunnel.name, tunnel.id);
        }
        Command::Tunnel {
            command: TunnelCommand::Remove { name },
        } => {
            remove_tunnel(&cli.config, &name)?;
            println!("Removed tunnel '{name}'");
        }
        Command::Start { tunnel } => {
            let config = load(&cli.config)?;
            let paths = runtime_paths_for(&config, &cli.config, &tunnel)?;
            let mut forward = start_tunnel(&config, &tunnel, paths.options())?;
            println!(
                "Tunnel '{tunnel}' started with OpenSSH process {}. Press Ctrl+C to stop.",
                forward.id()
            );
            println!("Diagnostics: {}", paths.log_path().display());
            wait_for_forward(&mut forward)?;
        }
    }
    Ok(())
}

fn list_tunnels(config: Config) {
    println!("NAME\tHOST\tLOCAL\tREMOTE\tTYPE");
    // `remote` 字段的语义随类型反转：local 是远端目标，remote 是远端监听端。
    // 表头固定为 REMOTE，因此这里用类型标注说明该列的实际含义。
    for tunnel in config.tunnels {
        let host = config
            .hosts
            .iter()
            .find(|host| host.id == tunnel.host_id)
            .map(|host| host.name.as_str())
            .unwrap_or("<missing>");
        let remote = tunnel
            .remote
            .as_ref()
            .map(|remote| format!("{}:{}", remote.host, remote.port))
            .unwrap_or_else(|| "-".into());
        let note = match tunnel.kind {
            ssh_forward_config::TunnelType::Remote => "  (远端监听端)",
            ssh_forward_config::TunnelType::Local => "  (远端目标)",
            ssh_forward_config::TunnelType::Dynamic => "",
        };
        println!(
            "{}\t{}\t{}:{}\t{}{}\t{:?}",
            tunnel.name, host, tunnel.local.host, tunnel.local.port, remote, note, tunnel.kind
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_forward_config::{Auth, AuthType, Endpoint, Host, Tunnel, TunnelType};

    const TUNNEL_ID: &str = "11111111-1111-1111-1111-111111111111";
    const CONFIG_PATH: &str = "E:/tmp/ssh-forward-cli-fixture/config.json";

    fn config_with_tunnel(name: &str) -> Config {
        let mut config = Config::default();
        config.hosts.push(Host {
            id: "host-1".into(),
            name: "example".into(),
            hostname: "example.test".into(),
            port: 22,
            username: "alice".into(),
            auth: Auth {
                kind: AuthType::Password,
                private_key: None,
                credential_id: Some("credential-secret".into()),
                encrypted_password: Some("encrypted-secret".into()),
            },
            jump_host_id: None,
            proxy_command: None,
            identities_only: None,
            certificate_file: None,
            compression: None,
            custom_options: Vec::new(),
            enabled: true,
        });
        config.tunnels.push(Tunnel {
            id: TUNNEL_ID.into(),
            name: name.into(),
            host_id: "host-1".into(),
            kind: TunnelType::Local,
            local: Endpoint::localhost(13306),
            remote: Some(Endpoint::localhost(3306)),
            gateway_ports: false,
            custom_options: Vec::new(),
            auto_start: false,
            auto_reconnect: true,
            auto_open_browser: false,
            browser_path: None,
            enabled: true,
        });
        config
    }

    #[test]
    fn start_options_isolate_known_hosts_and_enable_diagnostics() {
        let config = config_with_tunnel("database");
        let paths = runtime_paths_for(&config, Path::new(CONFIG_PATH), "database").unwrap();

        assert_eq!(
            paths.known_hosts(),
            Path::new("E:/tmp/ssh-forward-cli-fixture/known_hosts")
        );
        assert!(!paths.known_hosts().to_string_lossy().contains(".ssh"));
        let expected_log = format!("E:/tmp/ssh-forward-cli-fixture/logs/tunnel-{TUNNEL_ID}.log");
        assert_eq!(paths.log_path(), Path::new(&expected_log));
        let options = paths.options();
        assert!(options.known_hosts.is_some());
        assert!(options.log_path.is_some());
    }

    #[test]
    fn runtime_paths_for_rejects_an_unknown_tunnel() {
        let config = config_with_tunnel("database");
        let error = runtime_paths_for(&config, Path::new(CONFIG_PATH), "missing").unwrap_err();
        assert!(error.to_string().contains("missing"));
    }

    #[test]
    fn config_show_sanitizes_all_sensitive_fields() {
        let mut config = config_with_tunnel("database");
        let host = &mut config.hosts[0];
        host.auth.private_key = Some("C:/keys/id_ed25519".into());
        host.certificate_file = Some("C:/keys/id_ed25519-cert.pub".into());
        host.proxy_command = Some("ssh -W %h:%p bastion".into());
        host.custom_options = vec!["Compression=no".into()];
        let tunnel = &mut config.tunnels[0];
        tunnel.browser_path = Some("/admin?token=secret".into());
        tunnel.custom_options = vec!["Compression=no".into()];

        let sanitized = sanitize_for_sharing(&config);
        let host = &sanitized.hosts[0];
        assert_eq!(host.auth.kind, AuthType::SshAgent);
        assert_eq!(host.auth.encrypted_password, None);
        assert_eq!(host.auth.credential_id, None);
        assert_eq!(host.auth.private_key, None);
        assert_eq!(host.certificate_file, None);
        assert_eq!(host.proxy_command, None);
        assert!(host.custom_options.is_empty());
        let tunnel = &sanitized.tunnels[0];
        assert_eq!(tunnel.browser_path, None);
        assert!(tunnel.custom_options.is_empty());

        let encoded = serde_json::to_string(&sanitized).unwrap();
        for sensitive in [
            "encrypted-secret",
            "credential-secret",
            "id_ed25519",
            "bastion",
            "token=secret",
            "Compression",
        ] {
            assert!(!encoded.contains(sensitive), "{sensitive}");
        }
    }
}
