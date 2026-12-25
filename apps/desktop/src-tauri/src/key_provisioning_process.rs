use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use ssh_forward_config::{Config, Host};
use ssh_forward_ssh::ConnectionSpec;

const SSH_TIMEOUT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT: usize = 1024 * 1024;

pub(crate) fn prepare_connection(
    config: &Config,
    host: &Host,
    known_hosts: Option<&Path>,
    private_key: Option<&Path>,
) -> Result<Command, String> {
    let jump_host =
        ssh_forward_core::resolve_jump_host(config, host).map_err(|error| error.to_string())?;
    ConnectionSpec {
        settings: &config.settings,
        host,
        jump_host,
        known_hosts,
    }
    .prepare(vec!["-T".into()], private_key, &[])
    .map_err(|error| error.to_string())
}

pub(crate) fn run_ssh(
    mut command: Command,
    remote_command: &str,
    stdin: Option<&[u8]>,
) -> Result<Output, String> {
    command.arg(remote_command);
    ssh_output(&mut command, stdin, SSH_TIMEOUT)
}

fn ssh_output(
    command: &mut Command,
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output, String> {
    execute_output(
        command,
        stdin.map(<[u8]>::to_vec),
        timeout,
        &format!("OpenSSH 操作超时（{} 秒）", timeout.as_secs()),
    )
}

pub(crate) fn command_output(command: &mut Command) -> Result<Output, String> {
    command_output_with_timeout(command, Duration::from_secs(30))
}

fn command_output_with_timeout(command: &mut Command, timeout: Duration) -> Result<Output, String> {
    command_output_with_input(command, None, timeout)
}

pub(crate) fn command_output_with_input(
    command: &mut Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Output, String> {
    command.env("SSH_ASKPASS_REQUIRE", "never");
    execute_output(
        command,
        input,
        timeout,
        &format!("本地密钥工具操作超时（{} 毫秒）", timeout.as_millis()),
    )
}

fn execute_output(
    command: &mut Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    timeout_message: &str,
) -> Result<Output, String> {
    configure_hidden(command);
    #[cfg(unix)]
    ssh_forward_ssh::configure_process(command);
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    let (mut child, _process_job) = ssh_forward_ssh::ScopedProcessJob::spawn(command)
        .map_err(|error| format!("无法启动并管理工具进程树：{error}"))?;
    #[cfg(not(windows))]
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    #[cfg(unix)]
    let process_group = ssh_forward_ssh::process_group(&child);
    #[cfg(not(unix))]
    let process_group = ();
    // Drain both pipes while polling: a full pipe must not prevent process exit.
    let stdout = read_pipe(child.stdout.take().ok_or("Missing tool stdout")?);
    let stderr = read_pipe(child.stderr.take().ok_or("Missing tool stderr")?);
    let writer = input.map(|input| {
        let mut pipe = child.stdin.take().expect("piped stdin");
        thread::spawn(move || pipe.write_all(&input))
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            result => {
                terminate_tool_process(&mut child, process_group);
                break Err(match result {
                    Err(error) => error.to_string(),
                    _ => timeout_message.to_owned(),
                });
            }
        }
    };
    let status = status?;
    // Descendants can keep inherited pipes open after the direct child exits.
    // Never join a running IO thread beyond the original execution deadline.
    while !stdout.is_finished()
        || !stderr.is_finished()
        || writer.as_ref().is_some_and(|writer| !writer.is_finished())
    {
        if Instant::now() >= deadline {
            terminate_tool_process(&mut child, process_group);
            return Err(timeout_message.to_owned());
        }
        thread::sleep(Duration::from_millis(10));
    }
    let stdout = stdout.join().map_err(|_| "Tool stdout reader failed")?;
    let stderr = stderr.join().map_err(|_| "Tool stderr reader failed")?;
    let written = writer.map(|writer| writer.join());
    if let Some(written) = written {
        written
            .map_err(|_| "Tool stdin writer failed")?
            .map_err(|error| error.to_string())?;
    }
    Ok(Output {
        status,
        stdout: stdout.map_err(|error| error.to_string())?,
        stderr: stderr.map_err(|error| error.to_string())?,
    })
}

#[cfg(unix)]
fn terminate_tool_process(child: &mut Child, process_group: Option<ssh_forward_ssh::ProcessGroup>) {
    let _ = ssh_forward_ssh::terminate_process(child, process_group);
}

#[cfg(not(unix))]
fn terminate_tool_process(child: &mut Child, _process_group: ()) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
}

fn read_pipe(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || collect_output(&mut pipe))
}

fn collect_output(pipe: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(OUTPUT_LIMIT);
    let mut buffer = [0_u8; 8192];
    let mut exceeded = false;
    loop {
        let count = match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let retained = count.min(OUTPUT_LIMIT - bytes.len());
        bytes.extend_from_slice(&buffer[..retained]);
        exceeded |= retained < count;
        // Keep draining after the limit so the child cannot block on a full pipe.
    }
    if exceeded {
        return Err(std::io::Error::other(format!(
            "子进程输出超过单流 {OUTPUT_LIMIT} 字节上限，输出已丢弃"
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "key_provisioning_process_tests.rs"]
mod tests;

pub(crate) fn configure_hidden(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}
