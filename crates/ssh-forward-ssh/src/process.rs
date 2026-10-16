use std::{
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread::JoinHandle,
};

use crate::{
    ForwardSpec, SshError,
    arguments::{check_local_port, openssh_arguments},
    askpass::{self, AskpassScript},
    logging::Diagnostics,
};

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
    _askpass: Option<AskpassScript>,
    diagnostics: Arc<Mutex<Diagnostics>>,
    stderr_reader: Option<JoinHandle<()>>,
    log_path: Option<PathBuf>,
}

impl OpenSshForward {
    pub fn start(spec: &ForwardSpec<'_>) -> Result<Self, SshError> {
        check_local_port(spec.tunnel)?;
        let diagnostics = Arc::new(Mutex::new(Diagnostics::new(spec.log_path)));
        if let Ok(mut diagnostics) = diagnostics.lock() {
            diagnostics.record(&format!(
                "--- start tunnel={} type={:?} target={}@{}:{} ---",
                spec.tunnel.name,
                spec.tunnel.kind,
                spec.host.username,
                spec.host.hostname,
                spec.host.port
            ));
        }

        let askpass = askpass::prepare(spec.password)?;
        let mut command = Command::new("ssh");
        command
            .args(openssh_arguments(spec))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        crate::unix_process::configure(&mut command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        if let Some(password) = spec.password {
            let script = askpass.as_ref().expect("password requires askpass script");
            command.env("SSH_ASKPASS", script.path());
            command.env("SSH_ASKPASS_REQUIRE", "force");
            command.env("DISPLAY", "ssh-forward");
            command.env("SSH_FORWARD_PASSWORD", password);
        }

        let mut child = command.spawn().map_err(SshError::Start)?;
        #[cfg(unix)]
        let process_group = crate::unix_process::process_group(&child);
        #[cfg(windows)]
        if let Err(error) = crate::windows_job::assign_to_job(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SshError::Start(error));
        }
        let stderr_reader = child
            .stderr
            .take()
            .map(|stderr| spawn_stderr_reader(stderr, Arc::clone(&diagnostics)));
        Ok(Self {
            child,
            exit_status: None,
            #[cfg(unix)]
            process_group,
            _askpass: askpass,
            diagnostics,
            stderr_reader,
            log_path: spec.log_path.map(Path::to_path_buf),
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn is_running(&mut self) -> Result<bool, SshError> {
        if self.exit_status.is_some() {
            return Ok(false);
        }
        self.exit_status = self.child.try_wait().map_err(SshError::Start)?;
        Ok(self.exit_status.is_none())
    }

    pub fn stderr_tail(&self) -> Vec<String> {
        self.diagnostics
            .lock()
            .map(|diagnostics| diagnostics.tail())
            .unwrap_or_default()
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

        #[cfg(not(unix))]
        {
            if self.child.try_wait().map_err(SshError::Start)?.is_none() {
                self.child.kill().map_err(SshError::Start)?;
                self.child.wait().map_err(SshError::Start)?;
            }
            Ok(())
        }
    }

    fn join_reader(&mut self) {
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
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
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let _ = read_stderr(stderr, |line| match diagnostics.lock() {
            Ok(mut diagnostics) => {
                diagnostics.record(&line);
                true
            }
            Err(_) => false,
        });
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
        let count = reader.read_until(b'\n', &mut bytes)?;
        if count == 0 {
            return Ok(());
        }
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
        }
        if !record(String::from_utf8_lossy(&bytes).into_owned()) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OpenSshForward, read_stderr, spawn_stderr_reader};
    use crate::logging::Diagnostics;
    use std::{
        process::{Command, Stdio},
        sync::{Arc, Mutex},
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
        let stderr_reader = child
            .stderr
            .take()
            .map(|stderr| spawn_stderr_reader(stderr, Arc::clone(&diagnostics)));
        child.wait().unwrap();
        let mut forward = OpenSshForward {
            child,
            exit_status: None,
            #[cfg(unix)]
            process_group: None,
            _askpass: None,
            diagnostics,
            stderr_reader,
            log_path: None,
        };
        let tail = forward.exit_stderr_tail();
        assert_eq!(
            tail.iter().map(|line| line.trim_end()).collect::<Vec<_>>(),
            vec!["final-error"]
        );
    }
}
