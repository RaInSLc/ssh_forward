use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use ssh_forward_config::{AuthType, Config, Host};

const SSH_TIMEOUT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT: usize = 1024 * 1024;

fn bracket_ipv6(host: &str) -> String {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

fn ssh_destination(username: &str, hostname: &str, port: u16) -> String {
    format!("{username}@{}:{port}", bracket_ipv6(hostname))
}

fn ssh_login_target(username: &str, hostname: &str) -> String {
    format!("{username}@{}", bracket_ipv6(hostname))
}

pub(crate) fn connection_arguments(
    config: &Config,
    host: &Host,
    known_hosts: Option<&Path>,
    password_only: bool,
    private_key: Option<&Path>,
) -> Result<Vec<String>, String> {
    let mut args = vec![
        "-T".into(),
        "-o".into(),
        format!("ConnectTimeout={}", config.settings.connect_timeout_seconds),
        "-o".into(),
        format!(
            "StrictHostKeyChecking={}",
            config.settings.host_key_policy.openssh_value()
        ),
        "-o".into(),
        "NumberOfPasswordPrompts=1".into(),
    ];
    if let Some(path) = known_hosts {
        args.extend([
            "-o".into(),
            format!("UserKnownHostsFile={}", path.display()),
        ]);
    }
    if password_only {
        args.extend([
            "-o".into(),
            "PreferredAuthentications=keyboard-interactive,password".into(),
            "-o".into(),
            "PubkeyAuthentication=no".into(),
        ]);
    } else if let Some(key) = private_key {
        args.extend([
            "-o".into(),
            "BatchMode=yes".into(),
            "-o".into(),
            "PreferredAuthentications=publickey".into(),
            "-o".into(),
            "PasswordAuthentication=no".into(),
            "-o".into(),
            "KbdInteractiveAuthentication=no".into(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
            "-i".into(),
            key.display().to_string(),
        ]);
    } else if host.auth.kind == AuthType::PrivateKey {
        if let Some(key) = &host.auth.private_key {
            args.extend([
                "-i".into(),
                key.clone(),
                "-o".into(),
                "IdentitiesOnly=yes".into(),
                "-o".into(),
                "BatchMode=yes".into(),
            ]);
        }
    } else {
        args.extend(["-o".into(), "BatchMode=yes".into()]);
    }
    if let Some(proxy) = &host.proxy_command {
        args.extend(["-o".into(), format!("ProxyCommand={proxy}")]);
    }
    if let Some(jump_id) = &host.jump_host_id
        && let Some(jump) = config.hosts.iter().find(|item| item.id == *jump_id)
    {
        if jump.auth.kind == AuthType::Password {
            return Err("密钥向导暂不支持需要独立密码的跳板机".into());
        }
        args.extend([
            "-J".into(),
            ssh_destination(&jump.username, &jump.hostname, jump.port),
        ]);
    }
    args.extend([
        "-p".into(),
        host.port.to_string(),
        "--".into(),
        ssh_login_target(&host.username, &host.hostname),
    ]);
    Ok(args)
}

pub(crate) fn run_ssh(
    args: Vec<String>,
    remote_command: Option<&str>,
    stdin: Option<&[u8]>,
    password: Option<&str>,
) -> Result<Output, String> {
    let askpass = password.map(create_askpass).transpose()?;
    let mut command = Command::new("ssh");
    command.args(args);
    if let Some(remote) = remote_command {
        command.arg(remote);
    }
    if let (Some(password), Some(script)) = (password, askpass.as_ref()) {
        command
            .env("SSH_ASKPASS", &script.path)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "ssh-forward")
            .env("SSH_FORWARD_PASSWORD", password);
    }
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

struct Askpass {
    path: PathBuf,
}
impl Drop for Askpass {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(windows)]
fn create_askpass(_password: &str) -> Result<Askpass, String> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "ssh-forward-provision-{}-{nonce}.cmd",
        std::process::id()
    ));
    fs::write(&path, "@echo off\r\npowershell.exe -NoProfile -Command \"[Console]::Out.Write($env:SSH_FORWARD_PASSWORD)\"\r\n")
        .map_err(|error| format!("无法创建 askpass：{error}"))?;
    Ok(Askpass { path })
}

#[cfg(not(windows))]
fn create_askpass(_password: &str) -> Result<Askpass, String> {
    Err("当前平台不支持自动密码部署".into())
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
