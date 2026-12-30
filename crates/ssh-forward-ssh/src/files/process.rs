use std::{
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use super::{WINDOW, wire};

struct OwnedProcess {
    child: Child,
    #[cfg(windows)]
    _job: crate::ScopedProcessJob,
    #[cfg(unix)]
    group: Option<crate::ProcessGroup>,
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        #[cfg(unix)]
        let _ = crate::terminate_process(&mut self.child, self.group);
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Kept separate from the protocol mutex so closing a tab interrupts pending I/O.
pub struct Process {
    inner: Mutex<Option<OwnedProcess>>,
    diagnostic: Arc<Mutex<Option<&'static str>>>,
}

impl Process {
    pub fn stop(&self) {
        let process = self.inner.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(process);
    }

    pub fn running(&self) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_mut()
            .is_some_and(|p| matches!(p.child.try_wait(), Ok(None)))
    }

    fn failed(&self) -> io::Error {
        self.stop();
        let reason = self.diagnostic.lock().ok().and_then(|guard| *guard);
        io::Error::new(
            io::ErrorKind::NotConnected,
            reason.unwrap_or("SFTP 连接中断，请检查网络、SSH 登录和服务器 SFTP 子系统"),
        )
    }
}

fn diagnostic(line: &str) -> Option<&'static str> {
    if line.contains("host key verification failed")
        || line.contains("host identification has changed")
        || line.contains("strict checking")
    {
        Some("主机指纹校验失败，请先核对服务器与跳板机的可信指纹")
    } else if line.contains("permission denied")
        || line.contains("authentication failed")
        || line.contains("signing failed")
        || line.contains("load key")
    {
        Some("SSH 认证失败，请检查服务器与跳板的登录设置。带口令私钥请先在 Agent 中解锁")
    } else if line.contains("subsystem request failed") {
        Some("服务器拒绝 SFTP 子系统，请检查远程 SFTP 是否启用")
    } else if line.contains("connection refused") || line.contains("timed out") {
        Some("SSH 连接被拒绝或超时，请检查网络和端口")
    } else if line.contains("could not resolve hostname") {
        Some("无法解析 SSH 主机名，请检查地址与 DNS")
    } else {
        None
    }
}

fn drain_errors(mut stderr: impl Read, hint: Arc<Mutex<Option<&'static str>>>) {
    let mut buf = [0; 2048];
    let mut tail = String::new();
    while let Ok(count) = stderr.read(&mut buf) {
        if count == 0 {
            break;
        }
        tail.push_str(&String::from_utf8_lossy(&buf[..count]).to_ascii_lowercase());
        if let Some(message) = diagnostic(&tail)
            && let Ok(mut value) = hint.lock()
        {
            value.get_or_insert(message);
        }
        if tail.len() > 4096 {
            tail = tail
                .chars()
                .rev()
                .take(128)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
        }
    }
}

// Independent, bounded pipe readers/writers avoid a Windows pipe deadlock when
// a batch of writes fills stdout with acknowledgements before stdin is drained.
pub(super) struct Pipe {
    pub process: Arc<Process>,
    pub timeout: Duration,
    requests: mpsc::SyncSender<Vec<u8>>,
    replies: mpsc::Receiver<io::Result<Vec<u8>>>,
}

impl Pipe {
    pub fn spawn(mut command: Command, timeout: Duration) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        let (child, job) = crate::ScopedProcessJob::spawn(&mut command)?;
        #[cfg(unix)]
        crate::configure_process(&mut command);
        #[cfg(not(windows))]
        let child = command.spawn()?;
        let mut owned = OwnedProcess {
            #[cfg(windows)]
            _job: job,
            #[cfg(unix)]
            group: crate::process_group(&child),
            child,
        };
        let mut stdin = owned.child.stdin.take().ok_or_else(wire::invalid)?;
        let mut stdout = owned.child.stdout.take().ok_or_else(wire::invalid)?;
        let stderr = owned.child.stderr.take().ok_or_else(wire::invalid)?;
        let diagnostic = Arc::new(Mutex::new(None));
        let hint = Arc::clone(&diagnostic);
        let (send, outgoing) = mpsc::sync_channel::<Vec<u8>>(WINDOW);
        let (incoming, recv) = mpsc::sync_channel(WINDOW);
        thread::Builder::new()
            .name("sftp-errors".into())
            .spawn(move || drain_errors(stderr, hint))?;
        let fail = incoming.clone();
        thread::Builder::new()
            .name("sftp-write".into())
            .spawn(move || {
                for frame in outgoing {
                    if let Err(error) = stdin.write_all(&frame) {
                        let _ = fail.send(Err(error));
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("sftp-read".into())
            .spawn(move || {
                loop {
                    let packet = wire::packet(&mut stdout);
                    let last = packet.is_err();
                    if incoming.send(packet).is_err() || last {
                        break;
                    }
                }
            })?;
        Ok(Self {
            process: Arc::new(Process {
                inner: Mutex::new(Some(owned)),
                diagnostic,
            }),
            timeout,
            requests: send,
            replies: recv,
        })
    }

    pub fn send(&self, frame: Vec<u8>) -> io::Result<()> {
        if frame.len() > wire::MAX_PACKET + 4 {
            return Err(wire::invalid());
        }
        self.requests
            .try_send(frame)
            .map_err(|_| self.process.failed())
    }

    pub fn receive(&self) -> io::Result<Vec<u8>> {
        match self.replies.recv_timeout(self.timeout) {
            Ok(Ok(data)) => Ok(data),
            Ok(Err(e)) if e.kind() == io::ErrorKind::InvalidData => {
                self.process.stop();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.process.stop();
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "等待 SFTP 响应超时，请重新连接",
                ))
            }
            _ => Err(self.process.failed()),
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.process.stop();
    }
}
