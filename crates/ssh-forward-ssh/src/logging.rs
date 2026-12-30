use ssh_forward_config::{Tunnel, TunnelType};

use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};

const STDERR_TAIL_LIMIT: usize = 200;
const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;

pub fn rotated_log_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".1");
    PathBuf::from(name)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Rotation {
    Renamed,
    Truncated,
}

pub(crate) struct LogSink {
    file: File,
    path: PathBuf,
    bytes: u64,
    limit: u64,
}

impl LogSink {
    pub(crate) fn open(path: &Path) -> Option<Self> {
        Self::open_with_limit(path, LOG_MAX_BYTES)
    }

    pub(crate) fn open_with_limit(path: &Path, limit: u64) -> Option<Self> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).ok()?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        let bytes = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        Some(Self {
            file,
            path: path.to_path_buf(),
            bytes,
            limit,
        })
    }

    pub(crate) fn write_line(&mut self, line: &str) -> io::Result<()> {
        self.write_line_with(line, Self::rotate)
    }

    fn write_line_with<R>(&mut self, line: &str, rotate: R) -> io::Result<()>
    where
        R: FnOnce(&mut Self) -> io::Result<Rotation>,
    {
        let incoming = line.len() as u64 + 1;
        if self.bytes > 0 && self.bytes.saturating_add(incoming) > self.limit {
            rotate(self)?;
        }
        if let Err(error) = writeln!(self.file, "{line}") {
            self.refresh_bytes();
            return Err(error);
        }
        self.bytes = self.bytes.saturating_add(incoming);
        Ok(())
    }

    pub(crate) fn rotate(&mut self) -> io::Result<Rotation> {
        self.rotate_with(
            |from, to| std::fs::rename(from, to),
            |path| OpenOptions::new().create(true).append(true).open(path),
            |path| {
                OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(path)
                    .map(drop)
            },
        )
    }

    fn rotate_with<R, O, T>(&mut self, rename: R, reopen: O, truncate: T) -> io::Result<Rotation>
    where
        R: FnOnce(&Path, &Path) -> io::Result<()>,
        O: FnOnce(&Path) -> io::Result<File>,
        T: FnOnce(&Path) -> io::Result<()>,
    {
        let rotated = rotated_log_path(&self.path);
        let _ = std::fs::remove_file(&rotated);
        match rename(&self.path, &rotated) {
            Ok(()) => match reopen(&self.path) {
                Ok(file) => {
                    self.file = file;
                    self.bytes = 0;
                    Ok(Rotation::Renamed)
                }
                Err(error) => {
                    let _ = std::fs::rename(&rotated, &self.path);
                    self.refresh_bytes();
                    Err(error)
                }
            },
            Err(rename_error) => match truncate(&self.path) {
                Ok(()) => {
                    self.bytes = 0;
                    Ok(Rotation::Truncated)
                }
                Err(_) => {
                    self.refresh_bytes();
                    Err(rename_error)
                }
            },
        }
    }

    fn refresh_bytes(&mut self) {
        if let Ok(metadata) = self.file.metadata() {
            self.bytes = metadata.len();
        }
    }
}

#[derive(Default)]
pub(crate) struct Diagnostics {
    expected_local_port: Option<u16>,
    local_forward_confirmed: bool,
    local_listening_ips: Vec<IpAddr>,
    local_bind_error: Option<String>,
    expected_remote_confirmation: Option<String>,
    remote_forward_confirmed: bool,
    tail: VecDeque<String>,
    log: Option<LogSink>,
}

impl Diagnostics {
    pub(crate) fn new(log_path: Option<&Path>) -> Self {
        Self {
            expected_local_port: None,
            local_forward_confirmed: false,
            local_listening_ips: Vec::new(),
            local_bind_error: None,
            expected_remote_confirmation: None,
            remote_forward_confirmed: false,
            tail: VecDeque::new(),
            log: log_path.and_then(LogSink::open),
        }
    }

    pub(crate) fn expect_forward(&mut self, tunnel: &Tunnel) {
        match tunnel.kind {
            TunnelType::Local | TunnelType::Dynamic => {
                self.expected_local_port = Some(tunnel.local.port);
            }
            TunnelType::Remote => self.expect_remote_forward(tunnel),
        }
    }

    pub(crate) fn expect_remote_forward(&mut self, tunnel: &Tunnel) {
        if tunnel.kind == TunnelType::Remote
            && let Some(remote) = &tunnel.remote
        {
            let remote_host = remote
                .host
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']');
            let local_host = tunnel
                .local
                .host
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']');
            self.expected_remote_confirmation = Some(format!(
                "debug1: remote forward success for: listen {}:{}, connect {}:{}",
                remote_host, remote.port, local_host, tunnel.local.port
            ));
        }
    }

    pub(crate) fn local_forward_confirmed(&self) -> bool {
        self.local_forward_confirmed
    }

    pub(crate) fn local_listening_ips(&self) -> Vec<IpAddr> {
        self.local_listening_ips.clone()
    }

    pub(crate) fn local_bind_error(&self) -> Option<String> {
        self.local_bind_error.clone()
    }

    pub(crate) fn remote_forward_confirmed(&self) -> bool {
        self.remote_forward_confirmed
    }

    pub(crate) fn record(&mut self, line: &str) {
        let trimmed = line.trim_end();
        if let Some(port) = self.expected_local_port
            && let Some(rest) = trimmed.strip_prefix("debug1: Local forwarding listening on ")
            && let Some(host) = rest.strip_suffix(&format!(" port {port}."))
        {
            self.local_forward_confirmed = true;
            let host = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = host.parse::<IpAddr>()
                && !self.local_listening_ips.contains(&ip)
            {
                self.local_listening_ips.push(ip);
            }
        }
        if self.expected_local_port.is_some()
            && self.local_bind_error.is_none()
            && is_local_bind_error(trimmed)
        {
            self.local_bind_error = Some(trimmed.to_owned());
        }
        if self.expected_remote_confirmation.as_deref() == Some(trimmed) {
            self.remote_forward_confirmed = true;
        }
        if self.tail.len() == STDERR_TAIL_LIMIT {
            self.tail.pop_front();
        }
        self.tail.push_back(line.to_owned());
        if let Some(log) = self.log.as_mut() {
            let _ = log.write_line(line);
        }
    }

    pub(crate) fn tail(&self) -> Vec<String> {
        self.tail.iter().cloned().collect()
    }

    /// 单次业务故障只附加在运行状态，不触发重连或宣称目标服务已经停止。
    pub(crate) fn channel_warning(&self) -> Option<String> {
        use crate::ForwardFailure;
        self.tail.iter().rev().take(6).find_map(|line| {
            let kind = ForwardFailure::from_line(line)?;
            if matches!(kind, ForwardFailure::RemoteBind | ForwardFailure::LocalBind) {
                return None;
            }
            Some(format!("{} · {}", kind.title(), line.trim()))
        })
    }
}

fn is_local_bind_error(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("cannot listen to port")
        || (lower.contains("bind")
            && (lower.contains("address already in use")
                || lower.contains("permission denied")
                || lower.contains("cannot assign requested address")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ssh-forward-log-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rotates_and_bounds_two_generations() {
        let dir = test_dir("rotate");
        let path = dir.join("tunnel.log");
        let mut sink = LogSink::open_with_limit(&path, 128).unwrap();
        for index in 0..80 {
            sink.write_line(&format!("line-{index:03}")).unwrap();
        }
        let live = std::fs::metadata(&path).unwrap().len();
        let old = std::fs::metadata(rotated_log_path(&path)).unwrap().len();
        assert!(live <= 128);
        assert!(old <= 128);
    }

    #[test]
    fn successful_truncate_resets_bytes() {
        let dir = test_dir("truncate");
        let path = dir.join("tunnel.log");
        let mut sink = LogSink::open_with_limit(&path, 32).unwrap();
        sink.write_line("existing").unwrap();
        let result = sink.rotate_with(
            |_, _| Err(io::Error::other("rename failed")),
            |_| unreachable!(),
            |path| {
                OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(path)
                    .map(drop)
            },
        );
        assert_eq!(result.unwrap(), Rotation::Truncated);
        assert_eq!(sink.bytes, 0);
        assert_eq!(std::fs::metadata(path).unwrap().len(), 0);
    }

    #[test]
    fn failed_rotation_preserves_actual_length_and_rejects_write() {
        let dir = test_dir("failed");
        let path = dir.join("tunnel.log");
        let mut sink = LogSink::open_with_limit(&path, 8).unwrap();
        sink.write_line("1234567").unwrap();
        let result = sink.write_line_with("next", |sink| {
            sink.rotate_with(
                |_, _| Err(io::Error::other("rename failed")),
                |_| unreachable!(),
                |_| Err(io::Error::other("truncate failed")),
            )
        });
        assert!(result.is_err());
        assert_eq!(sink.bytes, 8);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 8);
    }

    #[test]
    fn existing_length_is_used_on_open() {
        let dir = test_dir("existing");
        let path = dir.join("tunnel.log");
        std::fs::write(&path, "x".repeat(30)).unwrap();
        let sink = LogSink::open_with_limit(&path, 16).unwrap();
        assert_eq!(sink.bytes, 30);
    }
}
