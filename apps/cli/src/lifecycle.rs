use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow};
use ssh_forward_ssh::{OpenSshForward, SshExitReport};

const POLL_INTERVAL: Duration = Duration::from_millis(150);

pub trait ForwardLifecycle {
    fn is_running(&mut self) -> Result<bool>;
    fn stop(&mut self) -> Result<()>;
    fn stderr_tail(&self) -> Vec<String>;
    fn exit_report(&mut self) -> Result<Option<SshExitReport>>;
    fn log_path(&self) -> Option<&Path>;
}

impl ForwardLifecycle for OpenSshForward {
    fn is_running(&mut self) -> Result<bool> {
        Ok(OpenSshForward::is_running(self)?)
    }

    fn stop(&mut self) -> Result<()> {
        Ok(OpenSshForward::stop(self)?)
    }

    fn stderr_tail(&self) -> Vec<String> {
        OpenSshForward::stderr_tail(self)
    }
    fn exit_report(&mut self) -> Result<Option<SshExitReport>> {
        Ok(OpenSshForward::exit_report(self)?)
    }

    fn log_path(&self) -> Option<&Path> {
        OpenSshForward::log_path(self)
    }
}

pub trait WaitEnvironment {
    fn interrupted(&mut self) -> bool;
    fn sleep(&mut self, duration: Duration);
}

struct ProcessEnvironment {
    interrupted: Arc<AtomicBool>,
}

impl WaitEnvironment for ProcessEnvironment {
    fn interrupted(&mut self) -> bool {
        self.interrupted.load(Ordering::SeqCst)
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

pub fn wait_for_forward(forward: &mut impl ForwardLifecycle) -> Result<()> {
    let interrupted = Arc::new(AtomicBool::new(false));
    let handler_flag = Arc::clone(&interrupted);
    ctrlc::set_handler(move || handler_flag.store(true, Ordering::SeqCst))
        .map_err(|error| anyhow!("cannot install Ctrl+C handler: {error}"))?;
    wait_with_environment(forward, &mut ProcessEnvironment { interrupted })
}

fn wait_with_environment(
    forward: &mut impl ForwardLifecycle,
    environment: &mut impl WaitEnvironment,
) -> Result<()> {
    loop {
        if environment.interrupted() {
            forward
                .stop()
                .map_err(|error| anyhow!("cannot stop OpenSSH after Ctrl+C: {error:#}"))?;
            return Ok(());
        }

        match forward.is_running() {
            Ok(true) => environment.sleep(POLL_INTERVAL),
            Ok(false) => {
                let report = forward.exit_report()?;
                let reason = report.as_ref().map_or_else(
                    || "OpenSSH exited unexpectedly".into(),
                    |report| format!("OpenSSH exited unexpectedly (code {:?})", report.code),
                );
                return Err(exit_error(
                    forward,
                    &reason,
                    report.map(|report| report.stderr_tail),
                ));
            }
            Err(error) => {
                return Err(exit_error(
                    forward,
                    &format!("cannot inspect OpenSSH process: {error:#}"),
                    None,
                ));
            }
        }
    }
}

fn exit_error(
    forward: &impl ForwardLifecycle,
    reason: &str,
    finalized_tail: Option<Vec<String>>,
) -> anyhow::Error {
    let tail = finalized_tail.unwrap_or_else(|| forward.stderr_tail());
    let diagnostics = if tail.is_empty() {
        "stderr tail is empty".to_owned()
    } else {
        format!("stderr tail:\n{}", tail.join("\n"))
    };
    match forward.log_path() {
        Some(path) => anyhow!("{reason}; {diagnostics}; diagnostics: {}", path.display()),
        None => anyhow!("{reason}; {diagnostics}"),
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, path::PathBuf};

    use super::*;

    struct FakeForward {
        probes: VecDeque<Result<bool>>,
        stopped: bool,
        tail: Vec<String>,
        log_path: Option<PathBuf>,
        exit_report: Option<SshExitReport>,
    }

    impl ForwardLifecycle for FakeForward {
        fn is_running(&mut self) -> Result<bool> {
            self.probes.pop_front().expect("unexpected probe")
        }

        fn stop(&mut self) -> Result<()> {
            self.stopped = true;
            Ok(())
        }

        fn stderr_tail(&self) -> Vec<String> {
            self.tail.clone()
        }
        fn exit_report(&mut self) -> Result<Option<SshExitReport>> {
            Ok(self.exit_report.clone())
        }

        fn log_path(&self) -> Option<&Path> {
            self.log_path.as_deref()
        }
    }

    struct FakeEnvironment {
        interrupts: VecDeque<bool>,
        sleeps: usize,
    }

    impl WaitEnvironment for FakeEnvironment {
        fn interrupted(&mut self) -> bool {
            self.interrupts.pop_front().unwrap_or(false)
        }

        fn sleep(&mut self, duration: Duration) {
            assert_eq!(duration, POLL_INTERVAL);
            self.sleeps += 1;
        }
    }

    fn forward(probes: impl IntoIterator<Item = Result<bool>>) -> FakeForward {
        FakeForward {
            probes: probes.into_iter().collect(),
            stopped: false,
            tail: vec!["connection reset".into()],
            log_path: Some(PathBuf::from("logs/tunnel.log")),
            exit_report: Some(SshExitReport {
                code: Some(255),
                success: false,
                stderr_tail: vec!["final error".into()],
            }),
        }
    }

    #[test]
    fn interrupt_stops_forward_and_succeeds() {
        let mut forward = forward([Ok(true)]);
        let mut environment = FakeEnvironment {
            interrupts: [false, true].into(),
            sleeps: 0,
        };

        wait_with_environment(&mut forward, &mut environment).unwrap();

        assert!(forward.stopped);
        assert_eq!(environment.sleeps, 1);
    }

    #[test]
    fn natural_exit_fails_with_diagnostics() {
        let mut forward = forward([Ok(false)]);
        let mut environment = FakeEnvironment {
            interrupts: [false].into(),
            sleeps: 0,
        };

        let error = wait_with_environment(&mut forward, &mut environment).unwrap_err();

        let message = error.to_string();
        assert!(message.contains("exited unexpectedly"));
        assert!(message.contains("final error"));
        assert!(message.contains("255"));
        assert!(message.contains("logs/tunnel.log"));
        assert!(!forward.stopped);
    }

    #[test]
    fn probe_error_fails_with_diagnostics() {
        let mut forward = forward([Err(anyhow!("access denied"))]);
        let mut environment = FakeEnvironment {
            interrupts: [false].into(),
            sleeps: 0,
        };

        let error = wait_with_environment(&mut forward, &mut environment).unwrap_err();

        let message = error.to_string();
        assert!(message.contains("cannot inspect"));
        assert!(message.contains("access denied"));
        assert!(message.contains("connection reset"));
        assert!(!forward.stopped);
    }
}
