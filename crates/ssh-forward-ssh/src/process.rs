use std::{
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ExitStatus, Stdio},
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crate::{
    ConnectionSpec, ForwardSpec, SshError,
    arguments::{check_local_port, forward_arguments},
    logging::Diagnostics,
};

const MAX_STDERR_LINE_BYTES: usize = 4096;
const READER_JOIN_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshExitReport {
    pub code: Option<i32>,
    pub success: bool,
    pub stderr_tail: Vec<String>,
}

pub struct OpenSshForward {
    child: Child,
    exit_status: Option<ExitStatus>,
    #[cfg(unix)]
    process_group: Option<libc::pid_t>,
    #[cfg(windows)]
    job: Option<crate::windows_job::ScopedProcessJob>,
    #[cfg(windows)]
    meter: crate::jump_meter::Monitoring,
    diagnostics: Arc<Mutex<Diagnostics>>,
    stderr_reader: Option<JoinHandle<()>>,
    reader_done: Arc<(Mutex<bool>, Condvar)>,
    log_path: Option<PathBuf>,
}

impl OpenSshForward {
    pub fn start(spec: &ForwardSpec<'_>) -> Result<Self, SshError> {
        Self::start_inner(spec, false)
    }

    pub fn start_monitored(spec: &ForwardSpec<'_>) -> Result<Self, SshError> {
        Self::start_inner(spec, true)
    }

    fn start_inner(spec: &ForwardSpec<'_>, monitor: bool) -> Result<Self, SshError> {
        #[cfg(not(windows))]
        let _ = monitor;
        check_local_port(spec.tunnel)?;
        let diagnostics = Arc::new(Mutex::new(Diagnostics::new(spec.log_path)));
        if let Ok(mut diagnostics) = diagnostics.lock() {
            diagnostics.expect_forward(spec.tunnel);
            diagnostics.record(&format!(
                "--- start tunnel={} type={:?} target={}@{}:{} ---",
                spec.tunnel.name,
                spec.tunnel.kind,
                spec.host.username,
                spec.host.hostname,
                spec.host.port
            ));
        }

        let connection = ConnectionSpec {
            settings: spec.settings,
            host: spec.host,
            jump_host: spec.jump_host,
            known_hosts: spec.known_hosts,
        };
        let arguments = forward_arguments(spec.tunnel);
        #[cfg(windows)]
        let (mut command, meter) =
            crate::jump_meter::prepare_forward(spec, monitor, &connection, arguments)?;
        #[cfg(not(windows))]
        let mut command = connection.prepare(arguments, None, &spec.tunnel.custom_options)?;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        crate::unix_process::configure(&mut command);

        #[cfg(windows)]
        let (mut child, job) = {
            let (child, job) = crate::windows_job::ScopedProcessJob::spawn(&mut command)
                .map_err(SshError::Start)?;
            (child, Some(job))
        };
        #[cfg(not(windows))]
        let mut child = command.spawn().map_err(SshError::Start)?;
        #[cfg(unix)]
        let process_group = crate::unix_process::process_group(&child);

        let reader_done = Arc::new((Mutex::new(false), Condvar::new()));
        let stderr_reader = child.stderr.take().map(|stderr| {
            spawn_stderr_reader(stderr, Arc::clone(&diagnostics), Arc::clone(&reader_done))
        });
        if stderr_reader.is_none()
            && let Ok(mut done) = reader_done.0.lock()
        {
            *done = true;
        }
        Ok(Self {
            child,
            exit_status: None,
            #[cfg(unix)]
            process_group,
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            meter,
            diagnostics,
            stderr_reader,
            reader_done,
            log_path: spec.log_path.map(Path::to_path_buf),
        })
    }

    /// One SSH stream per instance, either direct to the target or inside the jump.
    /// Includes protocol overhead. Do not add to per-service TCP counters.
    pub fn transport_bytes(&self) -> Option<(u64, u64)> {
        #[cfg(windows)]
        {
            self.meter.active()?.totals()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    pub fn jump_transport_bytes(&self) -> Option<(u64, u64)> {
        #[cfg(windows)]
        if self.direct_transport().is_some() {
            return None;
        }
        self.transport_bytes()
    }

    #[cfg(windows)]
    pub fn direct_transport(&self) -> Option<crate::DirectTransport> {
        self.meter.active()?.direct_info()
    }

    #[cfg(windows)]
    pub fn transport_note(&self) -> Option<&'static str> {
        self.meter.note()
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Includes the proxy and the SSH connection to a jump host on Windows.
    /// If the job cannot be queried, retain only the directly owned child.
    pub fn managed_process_ids(&self) -> Vec<u32> {
        #[cfg(windows)]
        if let Some(job) = &self.job
            && let Ok(ids) = job.process_ids()
            && ids.contains(&self.id())
        {
            return ids;
        }
        vec![self.id()]
    }

    pub fn is_running(&mut self) -> Result<bool, SshError> {
        if self.exit_status.is_some() {
            return Ok(false);
        }
        self.exit_status = self.child.try_wait().map_err(SshError::Start)?;
        Ok(self.exit_status.is_none())
    }

    pub fn local_forward_confirmed(&self) -> bool {
        self.diagnostics
            .lock()
            .is_ok_and(|diagnostics| diagnostics.local_forward_confirmed())
    }

    pub fn local_listening_ips(&self) -> Vec<std::net::IpAddr> {
        self.diagnostics
            .lock()
            .map(|diagnostics| diagnostics.local_listening_ips())
            .unwrap_or_default()
    }

    pub fn local_bind_error(&self) -> Option<String> {
        self.diagnostics
            .lock()
            .ok()
            .and_then(|diagnostics| diagnostics.local_bind_error())
    }

    pub fn remote_forward_confirmed(&self) -> bool {
        self.diagnostics
            .lock()
            .is_ok_and(|diagnostics| diagnostics.remote_forward_confirmed())
    }

    pub fn stderr_tail(&self) -> Vec<String> {
        self.diagnostics
            .lock()
            .map(|diagnostics| diagnostics.tail())
            .unwrap_or_default()
    }

    /// 检查近期 stderr 中是否存在本地转发通道打开失败（远端目标不可达）。
    pub fn recent_channel_warning(&self) -> Option<String> {
        const KEYWORDS: [&str; 3] = [
            "open failed",
            "connect failed",
            "administratively prohibited",
        ];
        let line = self.diagnostics.lock().ok()?.last_matching(&KEYWORDS)?;
        Some(format!("远端目标不可达：{}", line.trim()))
    }

    pub fn exit_stderr_tail(&mut self) -> Vec<String> {
        self.join_reader();
        self.stderr_tail()
    }

    pub fn exit_report(&mut self) -> Result<Option<SshExitReport>, SshError> {
        if self.exit_status.is_none() {
            self.exit_status = self.child.try_wait().map_err(SshError::Start)?;
        }
        let Some(status) = self.exit_status else {
            return Ok(None);
        };
        self.join_reader();
        Ok(Some(SshExitReport {
            code: status.code(),
            success: status.success(),
            stderr_tail: self.stderr_tail(),
        }))
    }

    pub fn diagnostics_text(&self) -> String {
        self.stderr_tail().join("\n")
    }

    pub fn log_path(&self) -> Option<&Path> {
        self.log_path.as_deref()
    }

    pub fn stop(&mut self) -> Result<(), SshError> {
        self.terminate()?;
        self.join_reader();
        Ok(())
    }

    fn terminate(&mut self) -> Result<(), SshError> {
        #[cfg(unix)]
        return crate::unix_process::terminate(&mut self.child, self.process_group)
            .map_err(SshError::Start);

        #[cfg(windows)]
        {
            // 关闭每隧道独立 Job Handle 会触发 JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE，
            // 同步终止 ssh 及其 ProxyCommand 等全部后代进程。
            drop(self.job.take());
            if self.child.try_wait().map_err(SshError::Start)?.is_none() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
            Ok(())
        }

        #[cfg(not(any(unix, windows)))]
        {
            if self.child.try_wait().map_err(SshError::Start)?.is_none() {
                self.child.kill().map_err(SshError::Start)?;
                self.child.wait().map_err(SshError::Start)?;
            }
            Ok(())
        }
    }

    fn join_reader(&mut self) {
        let Some(reader) = self.stderr_reader.take() else {
            return;
        };
        let deadline = Instant::now() + READER_JOIN_TIMEOUT;
        let (lock, cvar) = &*self.reader_done;
        if let Ok(mut done) = lock.lock() {
            while !*done {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    // 超时后放弃等待并 detach，避免后代进程持有 stderr 导致停止路径永久阻塞。
                    return;
                }
                let Ok((guard, _)) = cvar.wait_timeout(done, remaining) else {
                    return;
                };
                done = guard;
            }
        }
        let _ = reader.join();
    }
}

impl Drop for OpenSshForward {
    fn drop(&mut self) {
        let _ = self.terminate();
        self.join_reader();
    }
}

fn spawn_stderr_reader(
    stderr: ChildStderr,
    diagnostics: Arc<Mutex<Diagnostics>>,
    reader_done: Arc<(Mutex<bool>, Condvar)>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let _ = read_stderr(stderr, |line| match diagnostics.lock() {
            Ok(mut diagnostics) => {
                diagnostics.record(&line);
                true
            }
            Err(_) => false,
        });
        let (lock, cvar) = &*reader_done;
        if let Ok(mut done) = lock.lock() {
            *done = true;
            cvar.notify_all();
        }
    })
}

fn read_stderr<R, F>(reader: R, mut record: F) -> io::Result<()>
where
    R: Read,
    F: FnMut(String) -> bool,
{
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let mut truncated = false;
        let mut total_read = 0usize;
        loop {
            let chunk = reader.fill_buf()?;
            if chunk.is_empty() {
                break;
            }
            let newline = chunk.iter().position(|&b| b == b'\n');
            let take = newline.map_or(chunk.len(), |pos| pos + 1);
            total_read += take;
            if bytes.len() < MAX_STDERR_LINE_BYTES {
                let allow = (MAX_STDERR_LINE_BYTES - bytes.len()).min(take);
                bytes.extend_from_slice(&chunk[..allow]);
                if allow < take
                    && chunk[allow..take]
                        .iter()
                        .any(|&byte| byte != b'\r' && byte != b'\n')
                {
                    truncated = true;
                }
            } else if chunk[..take]
                .iter()
                .any(|&byte| byte != b'\r' && byte != b'\n')
            {
                truncated = true;
            }
            reader.consume(take);
            if newline.is_some() {
                break;
            }
        }
        if total_read == 0 {
            return Ok(());
        }
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
        }
        let mut line = String::from_utf8_lossy(&bytes).into_owned();
        if truncated {
            line.push_str(" ...[truncated]");
        }
        if !record(line) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_STDERR_LINE_BYTES, OpenSshForward, read_stderr, spawn_stderr_reader};
    use crate::logging::Diagnostics;
    use std::{
        process::{Command, Stdio},
        sync::{Arc, Condvar, Mutex},
    };

    #[test]
    fn invalid_utf8_does_not_stop_later_lines() {
        let input = b"valid\ninvalid-\xff\nstill-valid\n";
        let mut lines = Vec::new();
        read_stderr(&input[..], |line| {
            lines.push(line);
            true
        })
        .unwrap();
        assert_eq!(lines[0], "valid");
        assert_eq!(lines[1], "invalid-\u{fffd}");
        assert_eq!(lines[2], "still-valid");
    }

    #[test]
    fn oversized_stderr_line_is_truncated_safely() {
        let mut input = vec![b'a'; MAX_STDERR_LINE_BYTES + 2000];
        input.extend_from_slice(b"\nnext-line\n");
        let mut lines = Vec::new();
        read_stderr(&input[..], |line| {
            lines.push(line);
            true
        })
        .unwrap();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("...[truncated]"));
        assert!(lines[0].len() <= MAX_STDERR_LINE_BYTES + 20);
        assert_eq!(lines[1], "next-line");
    }

    #[test]
    fn line_exactly_at_limit_is_not_marked_truncated() {
        let mut input = vec![b'b'; MAX_STDERR_LINE_BYTES];
        input.push(b'\n');
        let mut lines = Vec::new();
        read_stderr(&input[..], |line| {
            lines.push(line);
            true
        })
        .unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), MAX_STDERR_LINE_BYTES);
        assert!(!lines[0].ends_with("...[truncated]"));
    }

    #[test]
    fn exit_tail_waits_for_final_stderr() {
        #[cfg(windows)]
        let mut child = Command::new("cmd")
            .args(["/C", "echo final-error 1>&2"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        #[cfg(unix)]
        let mut child = Command::new("sh")
            .args(["-c", "printf 'final-error\\n' >&2"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let diagnostics = Arc::new(Mutex::new(Diagnostics::new(None)));
        let reader_done = Arc::new((Mutex::new(false), Condvar::new()));
        let stderr_reader = child.stderr.take().map(|stderr| {
            spawn_stderr_reader(stderr, Arc::clone(&diagnostics), Arc::clone(&reader_done))
        });
        child.wait().unwrap();
        let mut forward = OpenSshForward {
            child,
            exit_status: None,
            #[cfg(unix)]
            process_group: None,
            #[cfg(windows)]
            job: None,
            #[cfg(windows)]
            meter: crate::jump_meter::Monitoring::Off,
            diagnostics,
            stderr_reader,
            reader_done,
            log_path: None,
        };
        let tail = forward.exit_stderr_tail();
        assert_eq!(
            tail.iter().map(|line| line.trim_end()).collect::<Vec<_>>(),
            vec!["final-error"]
        );
    }
}
