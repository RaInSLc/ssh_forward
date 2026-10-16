use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use ssh_forward_config::{AuthType, Config, Host};

const SSH_TIMEOUT: Duration = Duration::from_secs(30);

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
            format!("{}@{}:{}", jump.username, jump.hostname, jump.port),
        ]);
    }
    args.extend([
        "-p".into(),
        host.port.to_string(),
        format!("{}@{}", host.username, host.hostname),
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
    command
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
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
    configure_hidden(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动 OpenSSH：{error}"))?;
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .ok_or("无法写入 OpenSSH stdin")?
            .write_all(input)
            .map_err(|error| error.to_string())?;
    }
    let deadline = Instant::now() + SSH_TIMEOUT;
    loop {
        if child
            .try_wait()
            .map_err(|error| format!("无法检查 OpenSSH：{error}"))?
            .is_some()
        {
            return child
                .wait_with_output()
                .map_err(|error| format!("无法等待 OpenSSH：{error}"));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("OpenSSH 操作超时（30 秒）".into());
        }
        thread::sleep(Duration::from_millis(50));
    }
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
    configure_hidden(command);
    command
        .stdin(Stdio::null())
        .env("SSH_ASKPASS_REQUIRE", "never");
    command.output().map_err(|error| error.to_string())
}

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
