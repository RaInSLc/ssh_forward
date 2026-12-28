use std::{net::SocketAddr, sync::Mutex};

use serde::Serialize;
use ssh_forward_config::TunnelType;

use crate::runtime::ActiveTunnelMeta;

#[cfg(windows)]
#[path = "tcp_windows.rs"]
mod windows;
#[cfg(windows)]
pub(crate) use windows::listeners;

#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub(crate) pid: u32,
    pub(crate) state: u32,
    pub(crate) local: SocketAddr,
    pub(crate) peer: SocketAddr,
    pub(crate) created: Option<i64>,
}

#[derive(Default, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Counters {
    pub(crate) rx: Option<String>,
    pub(crate) tx: Option<String>,
    pub(crate) rtt_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) rtt_us: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) retransmitted_bytes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) byte_source: Option<&'static str>,
    pub(crate) retransmits: Option<u32>,
    pub(crate) data_note: Option<String>,
    pub(crate) path_note: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Connection {
    pub(crate) pid: u32,
    pub(crate) local: String,
    pub(crate) peer: Option<String>,
    pub(crate) family: &'static str,
    pub(crate) role: &'static str,
    pub(crate) state: &'static str,
    pub(crate) created: Option<String>,
    #[serde(flatten)]
    pub(crate) counters: Counters,
}

pub(crate) struct Table {
    pub(crate) rows: Vec<Row>,
    pub(crate) warnings: Vec<String>,
    pub(crate) failed_v4: bool,
    pub(crate) failed_v6: bool,
}

impl Table {
    pub(crate) fn covers(&self, host: &str) -> bool {
        match host
            .trim()
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
        {
            Ok(ip) if ip.is_ipv4() => !self.failed_v4,
            Ok(ip) if !ip.is_unspecified() => !self.failed_v6,
            _ => !self.failed_v4 && !self.failed_v6,
        }
    }
}

pub(crate) fn snapshot() -> Table {
    #[cfg(windows)]
    {
        windows::snapshot()
    }
    #[cfg(not(windows))]
    {
        Table {
            rows: Vec::new(),
            failed_v4: true,
            failed_v6: true,
            warnings: vec!["当前系统未提供进程级 TCP 采样，仍可查看 SSH 实例与路由".into()],
        }
    }
}

static PROBES: Mutex<Vec<(SocketAddr, SocketAddr)>> = Mutex::new(Vec::new());

pub(crate) struct Probe(Option<(SocketAddr, SocketAddr)>);
impl Probe {
    pub(crate) fn track(stream: &std::net::TcpStream) -> Self {
        let endpoints = stream.peer_addr().ok().zip(stream.local_addr().ok());
        if let Some(pair) = endpoints
            && let Ok(mut probes) = PROBES.lock()
        {
            probes.push(pair);
        }
        Self(endpoints)
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        if let Some(pair) = self.0
            && let Ok(mut probes) = PROBES.lock()
        {
            probes.retain(|item| *item != pair);
        }
    }
}

fn matches_endpoint(host: &str, addr: SocketAddr, allow_wildcard: bool) -> bool {
    let name = host.trim().trim_matches(['[', ']']);
    if name.eq_ignore_ascii_case("localhost") {
        return addr.ip().is_loopback();
    }
    if name == "*" && allow_wildcard {
        return true;
    }
    // Never resolve names while sampling. The managed process and correct port
    // are required independently; literal addresses must also match.
    name.parse::<std::net::IpAddr>().ok().is_none_or(|ip| {
        ip == addr.ip() || (allow_wildcard && ip.is_unspecified() && ip.is_ipv4() == addr.is_ipv4())
    })
}

fn role(row: &Row, meta: &ActiveTunnelMeta, primary: bool, owns_transport: bool) -> &'static str {
    let outer = meta.jump_hop.as_ref().or(meta.target_hop.as_ref());
    let transport = owns_transport
        && outer.is_some_and(|hop| {
            hop.proxy_command.is_none()
                && hop.port == row.peer.port()
                && matches_endpoint(&hop.hostname, row.peer, false)
        });
    let service = primary
        && match meta.kind {
            TunnelType::Local | TunnelType::Dynamic => {
                row.local.port() == meta.local_port
                    && matches_endpoint(&meta.local_host, row.local, true)
            }
            TunnelType::Remote => {
                row.peer.port() == meta.local_port
                    && matches_endpoint(&meta.local_host, row.peer, false)
            }
        };
    if row.state == 2 {
        return if service && meta.kind != TunnelType::Remote {
            "listener"
        } else {
            "other"
        };
    }
    if service && transport {
        return "ambiguous";
    }
    if service {
        if PROBES
            .lock()
            .is_ok_and(|p| p.contains(&(row.local, row.peer)))
        {
            return "probe";
        }
        return "service";
    }
    if transport { "transport" } else { "other" }
}

pub(crate) fn describe(
    row: &Row,
    meta: &ActiveTunnelMeta,
    primary: bool,
    owns_transport: bool,
    collect: bool,
) -> Connection {
    let role = role(row, meta, primary, owns_transport);
    let state = match row.state {
        1 => "CLOSED",
        2 => "LISTEN",
        3 => "SYN_SENT",
        4 => "SYN_RECEIVED",
        5 => "ESTABLISHED",
        6 => "FIN_WAIT_1",
        7 => "FIN_WAIT_2",
        8 => "CLOSE_WAIT",
        9 => "CLOSING",
        10 => "LAST_ACK",
        11 => "TIME_WAIT",
        12 => "DELETE_TCB",
        _ => "UNKNOWN",
    };
    let counters = if collect && row.state == 5 && matches!(role, "service" | "transport") {
        #[cfg(windows)]
        {
            windows::measure(row)
        }
        #[cfg(not(windows))]
        {
            Counters::default()
        }
    } else {
        Counters::default()
    };
    Connection {
        pid: row.pid,
        local: row.local.to_string(),
        peer: (row.state != 2).then(|| row.peer.to_string()),
        family: if row.local.is_ipv4() { "IPv4" } else { "IPv6" },
        role,
        state,
        created: row.created.map(|value| value.to_string()),
        counters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_forward_config::{Config, Tunnel};

    fn meta() -> ActiveTunnelMeta {
        let tunnel: Tunnel = serde_json::from_value(serde_json::json!({
            "name":"example", "id":"t", "host_id":"b", "type":"local",
            "local":{"host":"127.0.0.1","port":18080},
            "remote":{"host":"127.0.0.1","port":80}
        }))
        .unwrap();
        ActiveTunnelMeta::from_tunnel_in_config(&tunnel, &Config::default())
    }

    #[test]
    fn listener_business_reverse_and_closing_connections_are_distinct() {
        let mut meta = meta();
        let mut row = Row {
            local: "127.0.0.1:18080".parse().unwrap(),
            peer: "127.0.0.1:45678".parse().unwrap(),
            pid: 1,
            created: None,
            state: 2,
        };
        assert_eq!(role(&row, &meta, true, true), "listener");
        row.state = 5;
        assert_eq!(role(&row, &meta, true, true), "service");
        assert_eq!(role(&row, &meta, false, false), "other");
        meta.kind = TunnelType::Dynamic;
        assert_eq!(role(&row, &meta, true, true), "service");
        meta.kind = TunnelType::Remote;
        assert_eq!(role(&row, &meta, true, true), "other");
        std::mem::swap(&mut row.local, &mut row.peer);
        assert_eq!(role(&row, &meta, true, true), "service");
        row.state = 8;
        assert_eq!(describe(&row, &meta, true, true, false).state, "CLOSE_WAIT");
    }

    #[test]
    fn family_failures_only_hide_counts_that_depend_on_them() {
        let table = Table {
            rows: vec![],
            warnings: vec![],
            failed_v4: false,
            failed_v6: true,
        };
        assert!(table.covers("127.0.0.1"));
        assert!(table.covers("0.0.0.0"));
        assert!(!table.covers("localhost"));
        assert!(!table.covers("::1"));
        assert!(!table.covers("example.test"));
    }

    #[test]
    fn matching_reverse_target_and_transport_use_distinct_owners() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "version":2,
            "hosts":[{"id":"b","name":"B","hostname":"127.0.0.1","username":"example","port":18080,"auth":{"type":"ssh_agent"}}],
            "tunnels":[{"id":"t","name":"r","type":"remote","host_id":"b",
               "local":{"host":"127.0.0.1","port":18080},"remote":{"host":"127.0.0.1","port":8080}}]
        })).unwrap();
        let meta = ActiveTunnelMeta::from_tunnel_in_config(&cfg.tunnels[0], &cfg);
        let row = Row {
            local: "127.0.0.1:45567".parse().unwrap(),
            peer: "127.0.0.1:18080".parse().unwrap(),
            pid: 1,
            state: 5,
            created: Some(10),
        };
        assert_eq!(role(&row, &meta, true, false), "service");
        assert_eq!(role(&row, &meta, false, true), "transport");
        assert_eq!(role(&row, &meta, true, true), "ambiguous");
        assert_eq!(role(&row, &meta, false, false), "other");
    }

    #[cfg(windows)]
    #[test]
    fn native_table_recovers_only_our_side_and_excludes_health_probes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::net::TcpStream::connect(addr).unwrap();
        let (_server, peer) = listener.accept().unwrap();
        let table = snapshot();
        let row = table
            .rows
            .iter()
            .find(|row| {
                row.local == addr
                    && row.peer == peer
                    && row.pid == std::process::id()
                    && row.state == 5
            })
            .unwrap();
        let mut meta = meta();
        meta.local_port = addr.port();
        let probe = Probe::track(&client);
        assert_eq!(role(row, &meta, true, true), "probe");
        drop(probe);
        let connection = describe(row, &meta, true, true, true);
        assert_eq!(connection.role, "service");
        assert!(connection.counters.rx.is_some() || connection.counters.data_note.is_some());
    }
}
