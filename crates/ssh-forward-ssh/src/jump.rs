use std::{
    env, io,
    path::Path,
    process::{Command, Stdio},
};

use ssh_forward_config::Host;

use crate::{ConnectionSpec, SshError, connection};

pub(crate) const PROXY_FLAG: &str = "--ssh-forward-internal-proxy";
const PROXY_ARGS: &str = "SSH_FORWARD_PROXY_ARGS";
const PROXY_CREDENTIAL: &str = "SSH_FORWARD_PROXY_CREDENTIAL";

pub(crate) fn arguments(spec: &ConnectionSpec<'_>, jump: &Host) -> Vec<String> {
    let mut arguments = vec![
        "-F".into(),
        "none".into(),
        "-W".into(),
        connection::endpoint(&spec.host.hostname, spec.host.port),
    ];
    arguments.extend(connection::connection_arguments(
        spec.settings,
        jump,
        spec.known_hosts,
        None,
        true,
        &[],
    ));
    arguments
}

pub(crate) fn configure(
    command: &mut Command,
    spec: &ConnectionSpec<'_>,
    jump: &Host,
    credential: Option<&str>,
) -> Result<String, SshError> {
    let executable = env::current_exe().map_err(SshError::Start)?;
    let serialized = serde_json::to_string(&arguments(spec, jump))
        .map_err(io::Error::other)
        .map_err(SshError::Start)?;
    command.env(PROXY_ARGS, serialized);
    if let Some(credential) = credential {
        command.env(PROXY_CREDENTIAL, credential);
    }
    Ok(format!(
        "ProxyCommand={} {PROXY_FLAG}",
        quote_executable(&executable)
    ))
}

pub(crate) fn quote_executable(path: &Path) -> String {
    // OpenSSH expands percent tokens before executing its proxy command.
    let path = path.to_string_lossy().replace('%', "%%");
    #[cfg(windows)]
    return format!("\"{path}\"");
    #[cfg(not(windows))]
    return format!("'{}'", path.replace('\'', "'\\''"));
}

pub(crate) fn clear_environment(command: &mut Command) {
    #[cfg(windows)]
    command
        .env_remove(crate::sftp::JUMP_SESSION)
        .env_remove(crate::jump_meter::ENV)
        .env_remove(crate::jump_meter::DIRECT);
    command.env_remove(PROXY_ARGS);
    command.env_remove(PROXY_CREDENTIAL);
}

/// Internal OpenSSH ProxyCommand entry point. Its stdio is the SSH transport.
/// Dispatch before either shell parses arguments or starts its normal UI.
pub(crate) fn dispatch() {
    let mut arguments = env::args_os().skip(1);
    if arguments.next().as_deref() != Some(PROXY_FLAG.as_ref()) || arguments.next().is_some() {
        return;
    }
    match run_proxy() {
        Ok(status) => std::process::exit(status),
        Err(error) => {
            eprintln!("SSH transport: {error}");
            std::process::exit(255);
        }
    }
}

fn run_proxy() -> io::Result<i32> {
    #[cfg(windows)]
    if let Some(destination) = env::var_os(crate::jump_meter::DIRECT) {
        return crate::jump_meter::run_direct(destination);
    }
    let data = env::var(PROXY_ARGS).map_err(io::Error::other)?;
    let arguments: Vec<String> = serde_json::from_str(&data)?;
    let mut command = Command::new("ssh");
    command
        .args(arguments)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    clear_environment(&mut command);
    let credential = env::var(PROXY_CREDENTIAL).ok();
    crate::askpass::configure(&mut command, credential.as_deref()).map_err(io::Error::other)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        if credential.is_some() && env::var(crate::sftp::JUMP_SESSION).as_deref() == Ok("1") {
            crate::sftp::pin_askpass(&mut command)?;
        }
        command.creation_flags(CREATE_NO_WINDOW);
        if let Some(meter) = crate::jump_meter::Meter::from_environment() {
            return meter.run(&mut command);
        }
        Ok(command.status()?.code().unwrap_or(255))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(command.status()?.code().unwrap_or(255))
    }
}
