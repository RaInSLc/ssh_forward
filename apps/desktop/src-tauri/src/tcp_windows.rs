use std::{
    io,
    mem::{offset_of, size_of},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    ptr::{from_mut, null_mut},
};

use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::*,
    Networking::WinSock::{AF_INET, AF_INET6, IN6_ADDR, IN6_ADDR_0},
};

use super::{Counters, Row, Table};

const MAX_TABLE: usize = 64 * 1024 * 1024;

pub(super) fn snapshot() -> Table {
    let mut table = Table {
        rows: Vec::new(),
        warnings: Vec::new(),
        failed_v4: false,
        failed_v6: false,
    };
    for (family, label) in [(AF_INET, "IPv4"), (AF_INET6, "IPv6")] {
        if let Err(err) = read_family(family, true, &mut table.rows)
            && let Err(fallback) = read_family(family, false, &mut table.rows)
        {
            table.failed_v4 |= family == AF_INET;
            table.failed_v6 |= family == AF_INET6;
            table
                .warnings
                .push(format!("{label} 连接表不可用（{err} / {fallback}）"));
        }
    }
    table
}

pub(crate) fn listeners(targets: &[SocketAddr]) -> Result<Vec<(SocketAddr, u32)>, String> {
    let mut rows = Vec::new();
    for (family, v4) in [(AF_INET, true), (AF_INET6, false)] {
        if targets.iter().any(|addr| addr.is_ipv4() == v4) {
            read_family(family, false, &mut rows)
                .map_err(|e| format!("无法验证监听归属，系统 TCP 表查询失败（{e}）"))?;
        }
    }
    Ok(rows
        .into_iter()
        .filter(|row| row.state == 2)
        .map(|row| (row.local, row.pid))
        .collect())
}

fn read_family(family: u16, timestamp: bool, rows: &mut Vec<Row>) -> io::Result<()> {
    let class = if timestamp {
        TCP_TABLE_OWNER_MODULE_ALL
    } else {
        TCP_TABLE_OWNER_PID_ALL
    };
    let mut buffer = vec![0u64; 4096];
    for _ in 0..4 {
        let mut len = size_of_val(buffer.as_slice()) as u32;
        // SAFETY: the initialized buffer is 8-byte aligned, len is its allocated byte length.
        let rc = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut len,
                0,
                u32::from(family),
                class,
                0,
            )
        };
        if rc == ERROR_INSUFFICIENT_BUFFER && (len as usize) <= MAX_TABLE {
            buffer.resize((len as usize).div_ceil(8), 0);
            continue;
        }
        if rc != NO_ERROR {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let bytes = (len as usize).min(size_of_val(buffer.as_slice()));
        let count = buffer[0] as u32 as usize;
        // The first row can start after alignment padding. Never trust the count
        // until the complete typed array fits in the returned buffer.
        macro_rules! typed_rows {
            ($table:ty, $row:ty) => {{
                let offset = offset_of!($table, table);
                if bytes < offset || count > (bytes - offset) / size_of::<$row>() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                // SAFETY: the selected family/class fixes this C layout. The four
                // row types contain only integers and arrays. Range checked above.
                unsafe {
                    std::slice::from_raw_parts(
                        buffer.as_ptr().cast::<u8>().add(offset).cast::<$row>(),
                        count,
                    )
                }
            }};
        }
        macro_rules! append4 {
            ($r:ident, $stamp:expr) => {
                rows.push(Row {
                    pid: $r.dwOwningPid,
                    state: $r.dwState,
                    local: addr4($r.dwLocalAddr, $r.dwLocalPort),
                    peer: addr4($r.dwRemoteAddr, $r.dwRemotePort),
                    created: $stamp,
                })
            };
        }
        macro_rules! append6 {
            ($r:ident, $stamp:expr) => {
                rows.push(Row {
                    pid: $r.dwOwningPid,
                    state: $r.dwState,
                    local: addr6($r.ucLocalAddr, $r.dwLocalScopeId, $r.dwLocalPort),
                    peer: addr6($r.ucRemoteAddr, $r.dwRemoteScopeId, $r.dwRemotePort),
                    created: $stamp,
                })
            };
        }
        match (family, timestamp) {
            (AF_INET, true) => {
                for row in typed_rows!(MIB_TCPTABLE_OWNER_MODULE, MIB_TCPROW_OWNER_MODULE) {
                    append4!(
                        row,
                        (row.liCreateTimestamp > 0).then_some(row.liCreateTimestamp)
                    );
                }
            }
            (AF_INET, false) => {
                for row in typed_rows!(MIB_TCPTABLE_OWNER_PID, MIB_TCPROW_OWNER_PID) {
                    append4!(row, None);
                }
            }
            (_, true) => {
                for row in typed_rows!(MIB_TCP6TABLE_OWNER_MODULE, MIB_TCP6ROW_OWNER_MODULE) {
                    append6!(
                        row,
                        (row.liCreateTimestamp > 0).then_some(row.liCreateTimestamp)
                    );
                }
            }
            (_, false) => {
                for row in typed_rows!(MIB_TCP6TABLE_OWNER_PID, MIB_TCP6ROW_OWNER_PID) {
                    append6!(row, None);
                }
            }
        }
        return Ok(());
    }
    Err(io::Error::other("系统连接表持续变化"))
}

fn addr4(raw: u32, port: u32) -> SocketAddr {
    SocketAddr::new(
        Ipv4Addr::from(raw.to_ne_bytes()).into(),
        u16::from_be(port as u16),
    )
}

fn addr6(raw: [u8; 16], scope: u32, port: u32) -> SocketAddr {
    SocketAddr::V6(SocketAddrV6::new(
        Ipv6Addr::from(raw),
        u16::from_be(port as u16),
        0,
        u32::from_be(scope),
    ))
}

fn read_stat<T>(row: &Row, kind: TCP_ESTATS_TYPE, value: &mut T) -> Result<(), String> {
    let mut enabled = 0u8;
    let (output, size) = (from_mut(value).cast::<u8>(), size_of::<T>() as u32);
    // SAFETY: both DATA_RW_v0 and PATH_RW_v0 are a single BOOLEAN. Callers pair
    // each kind with its initialized ROD_v0 output. Nothing enables collection.
    let rc = match (row.local, row.peer) {
        (SocketAddr::V4(from), SocketAddr::V4(to)) => {
            let key = MIB_TCPROW_LH {
                Anonymous: MIB_TCPROW_LH_0 { dwState: row.state },
                dwLocalAddr: u32::from_ne_bytes(from.ip().octets()),
                dwLocalPort: u32::from(from.port().to_be()),
                dwRemoteAddr: u32::from_ne_bytes(to.ip().octets()),
                dwRemotePort: u32::from(to.port().to_be()),
            };
            unsafe {
                GetPerTcpConnectionEStats(
                    &key,
                    kind,
                    &mut enabled,
                    0,
                    1,
                    null_mut(),
                    0,
                    0,
                    output,
                    0,
                    size,
                )
            }
        }
        (SocketAddr::V6(from), SocketAddr::V6(to)) => {
            let key = MIB_TCP6ROW {
                State: row.state as i32,
                LocalAddr: IN6_ADDR {
                    u: IN6_ADDR_0 {
                        Byte: from.ip().octets(),
                    },
                },
                dwLocalScopeId: from.scope_id().to_be(),
                dwLocalPort: u32::from(from.port().to_be()),
                RemoteAddr: IN6_ADDR {
                    u: IN6_ADDR_0 {
                        Byte: to.ip().octets(),
                    },
                },
                dwRemoteScopeId: to.scope_id().to_be(),
                dwRemotePort: u32::from(to.port().to_be()),
            };
            unsafe {
                GetPerTcp6ConnectionEStats(
                    &key,
                    kind,
                    &mut enabled,
                    0,
                    1,
                    null_mut(),
                    0,
                    0,
                    output,
                    0,
                    size,
                )
            }
        }
        _ => return Err("地址族不一致".into()),
    };
    match rc {
        NO_ERROR if enabled == 1 => Ok(()),
        NO_ERROR => Err("系统未启用该连接的扩展统计".into()),
        ERROR_ACCESS_DENIED => Err("系统限制读取扩展统计".into()),
        code => Err(format!("统计不可用（系统返回 {code}）")),
    }
}

pub(super) fn measure(row: &Row) -> Counters {
    let mut result = Counters::default();
    let mut bytes = TCP_ESTATS_DATA_ROD_v0::default();
    match read_stat(row, TcpConnectionEstatsData, &mut bytes) {
        Ok(()) => {
            result.byte_source = Some("estats");
            result.rx = Some(bytes.DataBytesIn.to_string());
            result.tx = Some(bytes.DataBytesOut.to_string());
        }
        Err(note) => result.data_note = Some(note),
    }
    let mut path = TCP_ESTATS_PATH_ROD_v0::default();
    match read_stat(row, TcpConnectionEstatsPath, &mut path) {
        Ok(()) => {
            if path.CountRtt > 0 && path.SmoothedRtt != u32::MAX {
                result.rtt_ms = Some(path.SmoothedRtt);
            }
            result.retransmits = Some(path.PktsRetrans);
        }
        Err(note) => result.path_note = Some(note),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_table_preserves_ipv6_scope_and_network_byte_order() {
        assert_eq!(
            addr4(
                u32::from_ne_bytes([127, 0, 0, 1]),
                u32::from(443u16.to_be())
            )
            .to_string(),
            "127.0.0.1:443"
        );
        let addr = addr6(
            Ipv6Addr::LOCALHOST.octets(),
            7u32.to_be(),
            u32::from(8192u16.to_be()),
        );
        assert_eq!(addr.to_string(), "[::1%7]:8192");
    }
}
