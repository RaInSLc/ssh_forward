use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use ssh_forward_config::{Endpoint, TunnelType};

#[derive(Debug, Parser)]
#[command(
    name = "ssh-forward",
    version,
    about = "Manage secure local SSH port forwards"
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        default_value = "config.json",
        help = "Path to the JSON configuration file"
    )]
    pub config: PathBuf,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    Host {
        #[command(subcommand)]
        command: HostCommand,
    },
    Tunnel {
        #[command(subcommand)]
        command: TunnelCommand,
    },
    Start {
        tunnel: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    Path,
    Validate,
    Show,
}

#[derive(Debug, Subcommand)]
pub enum HostCommand {
    List,
    Add(HostAdd),
    Remove { name: String },
}

#[derive(Debug, Args)]
pub struct HostAdd {
    pub name: String,
    #[arg(long)]
    pub host: String,
    #[arg(long)]
    pub user: String,
    #[arg(long, default_value_t = 22)]
    pub port: u16,
    #[arg(long, help = "Private key path. Omit to use SSH Agent.")]
    pub key: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum TunnelCommand {
    List,
    Add(TunnelAdd),
    Remove { name: String },
}

#[derive(Debug, Args)]
pub struct TunnelAdd {
    pub name: String,
    #[arg(long)]
    pub host: String,
    #[arg(
        long = "type",
        value_name = "TYPE",
        value_enum,
        default_value_t = TunnelKindArg::Local,
        help = "Forwarding mode: local (-L), dynamic (SOCKS5, -D) or remote (-R)"
    )]
    pub kind: TunnelKindArg,
    #[arg(
        long,
        value_parser = parse_endpoint,
        help = "Local endpoint. For local/dynamic this is the listen address, for remote it is the local service to expose"
    )]
    pub local: Endpoint,
    #[arg(
        long,
        value_parser = parse_endpoint,
        help = "Remote endpoint. For local it is the target service, for remote it is the listen address on the SSH server. Not used by dynamic"
    )]
    pub remote: Option<Endpoint>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Path or security code appended when opening the local tunnel in a browser, e.g. /0bf9b742cb"
    )]
    pub browser_path: Option<String>,
}

/// `tunnel add --type` 的取值，与 [`TunnelType`] 一一对应。
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum TunnelKindArg {
    Local,
    Dynamic,
    Remote,
}

impl TunnelKindArg {
    /// 转换为配置模型中的隧道类型。
    pub fn into_tunnel_type(self) -> TunnelType {
        match self {
            Self::Local => TunnelType::Local,
            Self::Dynamic => TunnelType::Dynamic,
            Self::Remote => TunnelType::Remote,
        }
    }

    /// `--remote` 在该模式下的语义，用于错误提示。
    pub fn remote_description(self) -> &'static str {
        match self {
            Self::Local => "远端目标",
            Self::Remote => "远端监听",
            Self::Dynamic => "",
        }
    }
}

pub fn parse_endpoint(value: &str) -> Result<Endpoint, String> {
    let (host, port) = if let Some(bracketed) = value.strip_prefix('[') {
        let (host, suffix) = bracketed
            .split_once(']')
            .ok_or_else(|| "bracketed IPv6 endpoint must end with ]:PORT".to_owned())?;
        let port = suffix
            .strip_prefix(':')
            .ok_or_else(|| "bracketed IPv6 endpoint must end with ]:PORT".to_owned())?;
        (host, port)
    } else {
        if value.matches(':').count() != 1 {
            return Err("IPv6 endpoints must use bracket notation, for example [::1]:8080".into());
        }
        value
            .split_once(':')
            .ok_or_else(|| "endpoint must be HOST:PORT".to_owned())?
    };
    let port = port
        .parse::<u16>()
        .map_err(|_| "port must be an integer in range 1..=65535".to_owned())?;
    if host.trim().is_empty() || port == 0 {
        return Err("endpoint must contain a host and a port in range 1..=65535".into());
    }
    Ok(Endpoint {
        host: host.into(),
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::{TunnelKindArg, TunnelType, parse_endpoint};

    #[test]
    fn tunnel_kind_maps_one_to_one_onto_the_configuration_model() {
        for (argument, expected) in [
            (TunnelKindArg::Local, TunnelType::Local),
            (TunnelKindArg::Dynamic, TunnelType::Dynamic),
            (TunnelKindArg::Remote, TunnelType::Remote),
        ] {
            assert_eq!(argument.into_tunnel_type(), expected);
        }
    }

    /// `--remote` 的语义随模式反转（local 是目标、remote 是监听），
    /// 错误提示必须说清楚是哪一侧，否则用户会填反。
    #[test]
    fn remote_description_names_the_mode_specific_role() {
        assert_eq!(TunnelKindArg::Local.remote_description(), "远端目标");
        assert_eq!(TunnelKindArg::Remote.remote_description(), "远端监听");
        assert_eq!(TunnelKindArg::Dynamic.remote_description(), "");
    }

    #[test]
    fn parses_bracketed_ipv6_endpoint_without_brackets() {
        let endpoint = parse_endpoint("[::1]:8080").unwrap();
        assert_eq!(endpoint.host, "::1");
        assert_eq!(endpoint.port, 8080);
    }

    #[test]
    fn rejects_ambiguous_unbracketed_ipv6_endpoint() {
        let error = parse_endpoint("::1:8080").unwrap_err();
        assert!(error.contains("bracket"));
    }

    #[test]
    fn parses_hostname_endpoint() {
        let endpoint = parse_endpoint("database.internal:5432").unwrap();
        assert_eq!(endpoint.host, "database.internal");
        assert_eq!(endpoint.port, 5432);
    }
}
