use std::{
    io,
    os::unix::process::CommandExt,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

const TERMINATE_TIMEOUT: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

pub(crate) fn configure(command: &mut Command) {
    #[cfg(target_os = "linux")]
    let parent_pid = unsafe { libc::getpid() };

    unsafe {
        command.pre_exec(move || {
            if libc::setpgid(0, 0) == -1 {
                return Err(io::Error::last_os_error());
            }

            #[cfg(target_os = "linux")]
            {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent_pid {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "parent exited while preparing OpenSSH",
                    ));
                }
            }
            Ok(())
        });
    }
}

pub(crate) fn process_group(child: &Child) -> Option<libc::pid_t> {
    let child_pid = libc::pid_t::try_from(child.id()).ok()?;
    let group = unsafe { libc::getpgid(child_pid) };
    (group == child_pid && is_safe_group_target(group, current_process_group())).then_some(group)
}

pub(crate) fn terminate(child: &mut Child, process_group: Option<libc::pid_t>) -> io::Result<()> {
    if child.try_wait()?.is_some() && !process_group.is_some_and(group_exists) {
        return child.wait().map(drop);
    }

    let Some(group) =
        process_group.filter(|&group| is_safe_group_target(group, current_process_group()))
    else {
        return terminate_child(child);
    };

    if let Err(error) = signal_group(group, libc::SIGTERM) {
        let _ = terminate_child(child);
        return Err(error);
    }
    let mut first_error = None;
    let started = Instant::now();
    loop {
        if let Err(error) = child.try_wait()
            && first_error.is_none()
        {
            first_error = Some(error);
        }
        let exists = group_exists(group);
        match shutdown_step(exists, started.elapsed()) {
            ShutdownStep::Done => break,
            ShutdownStep::Kill => {
                if let Err(error) = signal_group(group, libc::SIGKILL)
                    && first_error.is_none()
                {
                    first_error = Some(error);
                }
                if first_error.is_some() {
                    let _ = child.kill();
                }
                break;
            }
            ShutdownStep::Wait => thread::sleep(POLL_INTERVAL),
        }
    }

    if child.try_wait()?.is_none()
        && let Err(error) = child.kill()
        && first_error.is_none()
    {
        first_error = Some(error);
    }
    if let Err(error) = child.wait()
        && first_error.is_none()
    {
        first_error = Some(error);
    }
    first_error.map_or(Ok(()), Err)
}

fn terminate_child(child: &mut Child) -> io::Result<()> {
    if child.try_wait()?.is_none() {
        child.kill()?;
    }
    child.wait().map(drop)
}

fn current_process_group() -> libc::pid_t {
    unsafe { libc::getpgrp() }
}

fn is_safe_group_target(group: libc::pid_t, current_group: libc::pid_t) -> bool {
    group > 0 && group != current_group
}

fn signal_group(group: libc::pid_t, signal: libc::c_int) -> io::Result<()> {
    let result = unsafe { libc::kill(-group, signal) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error)
    }
}

fn group_exists(group: libc::pid_t) -> bool {
    if unsafe { libc::kill(-group, 0) } == 0 {
        return true;
    }
    io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[derive(Debug, Eq, PartialEq)]
enum ShutdownStep {
    Wait,
    Kill,
    Done,
}

fn shutdown_step(group_exists: bool, elapsed: Duration) -> ShutdownStep {
    if !group_exists {
        ShutdownStep::Done
    } else if elapsed >= TERMINATE_TIMEOUT {
        ShutdownStep::Kill
    } else {
        ShutdownStep::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::{ShutdownStep, is_safe_group_target, shutdown_step};
    use std::time::Duration;

    #[test]
    fn group_target_rejects_invalid_and_current_groups() {
        assert!(!is_safe_group_target(-1, 20));
        assert!(!is_safe_group_target(0, 20));
        assert!(!is_safe_group_target(20, 20));
        assert!(is_safe_group_target(21, 20));
    }

    #[test]
    fn shutdown_waits_then_escalates_only_while_group_exists() {
        assert_eq!(
            shutdown_step(true, Duration::from_millis(999)),
            ShutdownStep::Wait
        );
        assert_eq!(
            shutdown_step(true, Duration::from_secs(1)),
            ShutdownStep::Kill
        );
        assert_eq!(
            shutdown_step(false, Duration::from_secs(1)),
            ShutdownStep::Done
        );
    }
}
