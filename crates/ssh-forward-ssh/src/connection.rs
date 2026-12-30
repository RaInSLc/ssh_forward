use std::{io, path::Path, process::Command};

use ssh_forward_config::{AuthType, Host, Settings};

use crate::{SshError, askpass, jump};

#[derive(Clone, Copy)]
enum Session<'a> {
    Forward,
    Terminal(&'a Path),
    Sftp(&'a Path),
    Subsystem,
}

pub struct ConnectionSpec<'a> {
    pub settings: &'a Settings,
    pub host: &'a Host,
    pub jump_host: Option<&'a Host>,
    pub known_hosts: Option<&'a Path>,
}

impl ConnectionSpec<'_> {
    pub fn prepare(
        &self,
        arguments: Vec<String>,
        identity_override: Option<&Path>,
        custom_options: &[String],
    ) -> Result<Command, SshError> {
        self.prepare_with_session(
            arguments,
            identity_override,
            custom_options,
            Session::Forward,
        )
    }

    /// 构建用于系统终端交互式登录的外层 `ssh` 命令。
    ///
    /// 复用与 [`Self::prepare`] 相同的跳板代理、DPAPI askpass 与 `known_hosts` 隔离，
    /// 但不附加 `BatchMode=yes`，允许带口令私钥在终端中交互提示输入口令。
    pub fn prepare_interactive(&self) -> Result<Command, SshError> {
        self.prepare_with_session(Vec::new(), None, &[], Session::Terminal(Path::new("ssh")))
    }

    /// 文件管理器的独立 SSH 登录。复用文件会话的路由和隔离选项，允许交互式 shell。
    pub fn prepare_ssh_console(&self, program: &Path) -> Result<Command, SshError> {
        self.prepare_console(Session::Terminal(program))
    }

    /// 使用系统 SFTP 交互客户端。跳板仍是独立的 SSH -W 进程。
    pub fn prepare_sftp(&self, program: &Path) -> Result<Command, SshError> {
        self.prepare_console(Session::Sftp(program))
    }

    fn prepare_console(&self, session: Session<'_>) -> Result<Command, SshError> {
        crate::sftp::validate_route(self)?;
        let mut args = Vec::new();
        crate::sftp::options(&mut args, self.host);
        let command = self.prepare_with_session(args, None, &[], session)?;
        self.session_environment(command)
    }

    /// Open a binary SFTP channel over SSH stdio without a PTY or a shell.
    pub fn prepare_sftp_subsystem(&self) -> Result<Command, SshError> {
        crate::sftp::validate_route(self)?;
        let mut args = vec!["-T".into(), "-s".into()];
        crate::sftp::options(&mut args, self.host);
        if self.host.auth.kind != AuthType::Password {
            option(&mut args, "BatchMode=yes");
        }
        let mut command = self.prepare_with_session(args, None, &[], Session::Subsystem)?;
        command.arg("sftp");
        self.session_environment(command)
    }

    fn session_environment(&self, command: Command) -> Result<Command, SshError> {
        #[cfg(windows)]
        let command = {
            let mut command = command;
            if self.host.auth.kind == AuthType::Password {
                crate::sftp::pin_askpass(&mut command).map_err(SshError::Start)?;
            }
            if self.jump_host.is_some() {
                command.env(crate::sftp::JUMP_SESSION, "1");
            }
            command
        };
        Ok(command)
    }

    fn prepare_with_session(
        &self,
        mut arguments: Vec<String>,
        identity_override: Option<&Path>,
        custom_options: &[String],
        session: Session<'_>,
    ) -> Result<Command, SshError> {
        let credential = if identity_override.is_none() {
            password_credential(self.host)?
        } else {
            None
        };
        if let Some(parent) = self.known_hosts.and_then(Path::parent)
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(SshError::Start)?;
        }

        let mut command = match session {
            Session::Terminal(program) | Session::Sftp(program) => Command::new(program),
            _ => Command::new("ssh"),
        };
        jump::clear_environment(&mut command);
        if credential.is_some()
            || self.jump_host.is_some()
            || identity_override.is_some()
            || matches!(session, Session::Sftp(_) | Session::Subsystem)
        {
            askpass::configure(&mut command, credential)?;
        }

        if let Some(host) = self.jump_host {
            arguments.extend(["-F".into(), "none".into()]);
            let proxy = jump::configure(&mut command, self, host, password_credential(host)?)?;
            option(&mut arguments, &proxy);
        }
        arguments.extend(connection_arguments_with_mode(
            self.settings,
            self.host,
            self.known_hosts,
            identity_override,
            self.jump_host.is_some() || matches!(session, Session::Subsystem),
            custom_options,
            session,
        ));
        command.args(arguments);
        Ok(command)
    }
}

fn password_credential(host: &Host) -> Result<Option<&str>, SshError> {
    if host.auth.kind != AuthType::Password {
        return Ok(None);
    }
    if !cfg!(windows) {
        return Err(SshError::Start(io::Error::new(
            io::ErrorKind::Unsupported,
            "password authentication is only supported on Windows",
        )));
    }
    host.auth
        .encrypted_password
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(Some)
        .ok_or_else(|| {
            SshError::Start(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "host '{}' has no Windows password credential; re-enter its password",
                    host.name
                ),
            ))
        })
}

pub(crate) fn bracket_ipv6(host: &str) -> String {
    let host = host.trim();
    if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

pub(crate) fn endpoint(host: &str, port: u16) -> String {
    format!("{}:{port}", bracket_ipv6(host))
}

pub(crate) fn option(arguments: &mut Vec<String>, value: &str) {
    arguments.extend(["-o".into(), value.into()]);
}

pub(crate) fn connection_arguments(
    settings: &Settings,
    host: &Host,
    known_hosts: Option<&Path>,
    identity_override: Option<&Path>,
    isolated: bool,
    custom_options: &[String],
) -> Vec<String> {
    connection_arguments_with_mode(
        settings,
        host,
        known_hosts,
        identity_override,
        isolated,
        custom_options,
        Session::Forward,
    )
}

fn connection_arguments_with_mode(
    settings: &Settings,
    host: &Host,
    known_hosts: Option<&Path>,
    identity_override: Option<&Path>,
    isolated: bool,
    custom_options: &[String],
    session: Session<'_>,
) -> Vec<String> {
    let mut arguments = Vec::new();
    for value in [
        format!("ConnectTimeout={}", settings.connect_timeout_seconds),
        format!(
            "StrictHostKeyChecking={}",
            settings.host_key_policy.openssh_value()
        ),
        format!(
            "ServerAliveInterval={}",
            settings.server_alive_interval_seconds
        ),
        format!("ServerAliveCountMax={}", settings.server_alive_count_max),
        format!(
            "TCPKeepAlive={}",
            if settings.tcp_keep_alive { "yes" } else { "no" }
        ),
    ] {
        option(&mut arguments, &value);
    }
    if let Some(path) = known_hosts {
        option(&mut arguments, &file_option("UserKnownHostsFile", path));
        option(&mut arguments, "GlobalKnownHostsFile=none");
    }
    if isolated {
        option(&mut arguments, "CanonicalizeHostname=no");
        option(&mut arguments, "ControlMaster=no");
        option(&mut arguments, "ControlPath=none");
        option(&mut arguments, "ForkAfterAuthentication=no");
    }

    if host.auth.kind == AuthType::Password && identity_override.is_none() {
        for value in [
            "PreferredAuthentications=keyboard-interactive,password",
            "PubkeyAuthentication=no",
            "NumberOfPasswordPrompts=1",
        ] {
            option(&mut arguments, value);
        }
    } else if (isolated || identity_override.is_some()) && matches!(session, Session::Forward) {
        option(&mut arguments, "BatchMode=yes");
        if identity_override.is_some() {
            option(&mut arguments, "PreferredAuthentications=publickey");
        }
    }
    let key = identity_override.or_else(|| {
        (host.auth.kind == AuthType::PrivateKey)
            .then(|| host.auth.private_key.as_deref().map(Path::new))
            .flatten()
    });
    if isolated && host.auth.kind == AuthType::SshAgent && identity_override.is_none() {
        option(&mut arguments, "IdentityFile=none");
        option(&mut arguments, "IdentitiesOnly=no");
    } else if identity_override.is_some() || host.identities_only.unwrap_or(key.is_some()) {
        option(&mut arguments, "IdentitiesOnly=yes");
    }
    if let Some(key) = key {
        if isolated {
            option(&mut arguments, "IdentityFile=none");
        }
        arguments.extend(["-i".into(), key.to_string_lossy().into_owned()]);
    }
    if let Some(cert) = &host.certificate_file
        && !cert.trim().is_empty()
    {
        option(
            &mut arguments,
            &file_option("CertificateFile", Path::new(cert)),
        );
    }
    if host.compression.unwrap_or(settings.compression) {
        arguments.push("-C".into());
    }
    if let Some(proxy) = &host.proxy_command
        && !proxy.trim().is_empty()
    {
        option(&mut arguments, &format!("ProxyCommand={proxy}"));
    }
    for value in host
        .custom_options
        .iter()
        .chain(custom_options)
        .map(|value| value.trim())
    {
        if !value.is_empty() {
            option(&mut arguments, value);
        }
    }
    let port_flag = if matches!(session, Session::Sftp(_)) {
        "-P"
    } else {
        "-p"
    };
    arguments.extend([
        port_flag.into(),
        host.port.to_string(),
        "--".into(),
        format!("{}@{}", host.username, bracket_ipv6(&host.hostname)),
    ]);
    arguments
}

/// 构建用于系统外部终端交互式登录的 OpenSSH 参数。
///
/// 绝不传递密码明文/密文，不附加 `-N` / `BatchMode=yes` / 转发端口参数，
/// 复用全局保活、`known_hosts` 隔离、跳板机、私钥与自定义选项。
pub fn interactive_ssh_arguments(
    settings: &Settings,
    host: &Host,
    jump_host: Option<&Host>,
    known_hosts: Option<&Path>,
) -> Vec<String> {
    let mut arguments = Vec::new();
    for value in [
        format!("ConnectTimeout={}", settings.connect_timeout_seconds),
        format!(
            "StrictHostKeyChecking={}",
            settings.host_key_policy.openssh_value()
        ),
        format!(
            "ServerAliveInterval={}",
            settings.server_alive_interval_seconds
        ),
        format!("ServerAliveCountMax={}", settings.server_alive_count_max),
        format!(
            "TCPKeepAlive={}",
            if settings.tcp_keep_alive { "yes" } else { "no" }
        ),
    ] {
        option(&mut arguments, &value);
    }
    if let Some(path) = known_hosts {
        option(&mut arguments, &file_option("UserKnownHostsFile", path));
        option(&mut arguments, "GlobalKnownHostsFile=none");
    }
    if let Some(jump) = jump_host {
        let jump_target = format!(
            "{}@{}:{}",
            jump.username,
            bracket_ipv6(&jump.hostname),
            jump.port
        );
        arguments.extend(["-J".into(), jump_target]);
    }
    if host.auth.kind == AuthType::Password {
        option(
            &mut arguments,
            "PreferredAuthentications=keyboard-interactive,password",
        );
        option(&mut arguments, "PubkeyAuthentication=no");
    }
    let key = (host.auth.kind == AuthType::PrivateKey)
        .then(|| host.auth.private_key.as_deref().map(Path::new))
        .flatten();
    if host.identities_only.unwrap_or(key.is_some()) {
        option(&mut arguments, "IdentitiesOnly=yes");
    }
    if let Some(key) = key {
        arguments.extend(["-i".into(), key.to_string_lossy().into_owned()]);
    }
    if let Some(cert) = &host.certificate_file
        && !cert.trim().is_empty()
    {
        option(
            &mut arguments,
            &file_option("CertificateFile", Path::new(cert)),
        );
    }
    if host.compression.unwrap_or(settings.compression) {
        arguments.push("-C".into());
    }
    if let Some(proxy) = &host.proxy_command
        && !proxy.trim().is_empty()
    {
        option(&mut arguments, &format!("ProxyCommand={proxy}"));
    }
    for value in host.custom_options.iter().map(|value| value.trim()) {
        if !value.is_empty() {
            option(&mut arguments, value);
        }
    }
    arguments.extend([
        "-p".into(),
        host.port.to_string(),
        "--".into(),
        format!("{}@{}", host.username, bracket_ipv6(&host.hostname)),
    ]);
    arguments
}

fn file_option(name: &str, path: &Path) -> String {
    let path = path.to_string_lossy().replace('%', "%%");
    #[cfg(windows)]
    let path = windows_path(&path);
    format!("{name}=\"{}\"", path.replace('"', "\\\""))
}

#[cfg(windows)]
fn windows_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    if let Some(host_path) = path.strip_prefix("//?/UNC/") {
        format!("//{host_path}")
    } else {
        path.strip_prefix("//?/").unwrap_or(&path).to_owned()
    }
}
