use std::{io, net::Ipv6Addr};

use ssh_forward_config::{AuthType, Host};

use crate::{ConnectionSpec, SshError, connection::option};

#[cfg(windows)]
pub(super) const JUMP_SESSION: &str = "SSH_FORWARD_SFTP_JUMP";

// Windows OpenSSH 9.5 can lose non-ASCII characters when it reads SSH_ASKPASS.
// Pin both the child's directory and an explicit relative file. Never search
// PATH for a credential helper, and never copy the executable or the password.
#[cfg(windows)]
pub(super) fn pin_askpass(command: &mut std::process::Command) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    if exe.as_os_str().as_encoded_bytes().is_ascii() {
        return Ok(());
    }
    let name = exe
        .file_name()
        .filter(|name| name.as_encoded_bytes().is_ascii())
        .ok_or_else(|| io::Error::other("请保留英文程序文件名，以便 Windows OpenSSH 读取密码"))?;
    let dir = exe
        .parent()
        .filter(|dir| dir.is_absolute())
        .ok_or_else(|| io::Error::other("无法确定密码辅助程序目录"))?;
    command.current_dir(dir);
    command.env("SSH_ASKPASS", std::path::Path::new(".").join(name));
    Ok(())
}

fn invalid(message: &str) -> SshError {
    SshError::Start(io::Error::new(io::ErrorKind::InvalidInput, message))
}

// The sftp positional argument accepts URI and host:path syntax. A configured
// host must never turn into an implicit download or a different destination.
fn valid_host(value: &str) -> bool {
    if value.is_empty() || value.starts_with('-') {
        return false;
    }
    if value.contains(':') {
        let raw = value
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(value);
        let addr = if let Some((ip, zone)) = raw.split_once('%') {
            if zone.is_empty()
                || !zone
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            {
                return false;
            }
            ip
        } else {
            raw
        };
        return addr.parse::<Ipv6Addr>().is_ok();
    }
    value
        .chars()
        .all(|c| c.is_alphanumeric() || "._-".contains(c))
}

pub(super) fn validate_route(spec: &ConnectionSpec<'_>) -> Result<(), SshError> {
    if spec.host.jump_host_id.as_deref() != spec.jump_host.map(|host| host.id.as_str())
        || spec
            .jump_host
            .is_some_and(|host| host.jump_host_id.is_some())
    {
        return Err(invalid("跳板与服务器配置不一致"));
    }
    if spec.known_hosts.is_none() {
        return Err(invalid("缺少主机指纹文件"));
    }
    for host in [Some(spec.host), spec.jump_host].into_iter().flatten() {
        if !host.enabled {
            return Err(invalid("服务器或跳板机已禁用"));
        }
        if !valid_host(&host.hostname)
            || host.username.is_empty()
            || host.username.starts_with('-')
            || host
                .username
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || ":/[]".contains(c))
        {
            return Err(invalid(
                "地址只接受主机名或 IP，请分别填写用户名和端口，不要附加路径",
            ));
        }
    }
    Ok(())
}

pub(super) fn options(args: &mut Vec<String>, host: &Host) {
    // Do not borrow an existing control socket or create incidental forwards.
    for value in [
        "ClearAllForwardings=yes",
        "ControlMaster=no",
        "ControlPath=none",
        "ForwardAgent=no",
        "PermitLocalCommand=no",
        "ForkAfterAuthentication=no",
        "UpdateHostKeys=no",
    ] {
        option(args, value);
    }
    if host.auth.kind != AuthType::Password {
        option(args, "PreferredAuthentications=publickey");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_is_never_a_uri_path_or_option() {
        for host in ["example.test", "srv-1", "::1", "[::1]", "fe80::123%5"] {
            assert!(valid_host(host), "{host}");
        }
        for host in [
            "",
            "-x",
            "a:b",
            "a@test",
            "sftp://test",
            "a/b",
            "[::1]:22",
            "::1%",
        ] {
            assert!(!valid_host(host), "{host}");
        }
    }
}
