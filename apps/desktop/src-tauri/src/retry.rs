use std::time::Duration;

use ssh_forward_ssh::ForwardFailure;

const RETRY_SECONDS: [u64; 6] = [1, 2, 4, 8, 16, 30];
pub(crate) const MAX_CONSECUTIVE_FAILURES: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorClass {
    Permanent,
    Transient,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorStage {
    Startup,
    Running,
}

#[cfg(test)]
pub(crate) fn classify_error(error: &str) -> ErrorClass {
    classify_error_for_stage(error, ErrorStage::Startup)
}

/// 区分启动建连阶段与运行期退出的错误分类：
/// 已建立的隧道在运行期普通断线退出时，stderr 尾部可能仍残留历史单次业务通道拒绝
/// （如 `administratively prohibited`），不应据此将后续普通断线误判为永久故障。
pub(crate) fn classify_error_for_stage(error: &str, stage: ErrorStage) -> ErrorClass {
    let message = error.to_ascii_lowercase();
    let always_permanent = [
        "permission denied",
        "authentication failed",
        "too many authentication failures",
        "no supported authentication methods",
        "unable to authenticate",
        "host identification has changed",
        "host key verification failed",
        "bad configuration",
        "bad forwarding specification",
        "invalid option",
        "cannot parse",
        "port forwarding is disabled",
        "address already in use",
        "is already in use or cannot be bound",
        "cannot listen to port",
        "bind: address in use",
        "remote port forwarding failed",
    ];
    let startup_only_permanent = ["administratively prohibited"];
    let cautious_auth = [
        "incorrect password",
        "invalid password",
        "password authentication failed",
        "password was rejected",
        "password is required",
        "missing password",
        "invalid private key",
        "failed to load private key",
        "private key file not found",
        "unprotected private key file",
        "bad permissions: ignore key",
    ];
    if always_permanent
        .iter()
        .chain(cautious_auth.iter())
        .any(|keyword| message.contains(keyword))
    {
        return ErrorClass::Permanent;
    }
    if stage == ErrorStage::Startup
        && startup_only_permanent
            .iter()
            .any(|keyword| message.contains(keyword))
    {
        return ErrorClass::Permanent;
    }
    ErrorClass::Transient
}

/// 统一异常弹窗的错误分类，随 TunnelStatus 序列化给前端（camelCase）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AlertKind {
    Forward(ForwardFailure),
    /// SSH 无法连接：网络不通、超时、认证失败、Host Key 变更等。
    SshUnreachable,
    /// 其他网络异常：兜底分类（DNS 抖动、连接被重置等）。
    NetworkError,
}

impl AlertKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            AlertKind::Forward(kind) => match kind {
                ForwardFailure::Denied => "forwardingDenied",
                ForwardFailure::RemoteBind => "remoteBindFailed",
                ForwardFailure::LocalBind => "localBindFailed",
                ForwardFailure::TargetConnect => "remoteServiceDown",
                ForwardFailure::ChannelOpen => "channelOpenFailed",
            },
            AlertKind::SshUnreachable => "sshUnreachable",
            AlertKind::NetworkError => "networkError",
        }
    }
}

/// 按行读取进程输出，避免旧的通道失败遮盖后续实际断线。
pub(crate) fn alert_kind(error: &str) -> AlertKind {
    let ssh_unreachable = [
        "connection refused",
        "connect to host",
        "connection timed out",
        "connection timeout",
        "no route to host",
        "host unreachable",
        "network unreachable",
        "connection reset",
        "connection closed by",
        "broken pipe",
        "software caused connection abort",
        "keepalive",
        "server alive",
        "could not resolve hostname",
        "temporary failure in name resolution",
        "permission denied",
        "authentication failed",
        "too many authentication failures",
        "no supported authentication methods",
        "unable to authenticate",
        "host identification has changed",
        "host key verification failed",
        "incorrect password",
        "invalid password",
        "password authentication failed",
        "password was rejected",
        "invalid private key",
        "failed to load private key",
        "private key file not found",
        "unprotected private key file",
        "bad permissions: ignore key",
    ];
    let mut proxy_closed = false;
    let mut stdio_failed = false;
    for line in error.lines().rev() {
        let lower = line.to_ascii_lowercase();
        // A 的 -W 请求失败时，外层 SSH 还会打印这两条收尾信息。
        // 只有同一次失败带有 stdio 标记，才向前追溯具体通道原因。
        if lower.contains("connection closed by unknown port 65535")
            || lower.contains("kex_exchange_identification: connection closed by remote host")
        {
            proxy_closed = true;
            continue;
        }
        if lower.contains("stdio forwarding failed") {
            stdio_failed = true;
            continue;
        }
        if let Some(kind) = ForwardFailure::from_line(line) {
            if proxy_closed && !stdio_failed {
                return AlertKind::SshUnreachable;
            }
            return AlertKind::Forward(kind);
        }
        if ssh_unreachable
            .iter()
            .any(|keyword| lower.contains(keyword))
        {
            return AlertKind::SshUnreachable;
        }
    }
    if stdio_failed {
        AlertKind::Forward(ForwardFailure::ChannelOpen)
    } else if proxy_closed {
        AlertKind::SshUnreachable
    } else {
        AlertKind::NetworkError
    }
}

pub(crate) fn retry_delay(id: &str, attempt: u32) -> Duration {
    let index = attempt
        .saturating_sub(1)
        .min((RETRY_SECONDS.len() - 1) as u32) as usize;
    let jitter = id.bytes().fold(0_u64, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u64::from(byte))
    }) % 251;
    Duration::from_secs(RETRY_SECONDS[index]) + Duration::from_millis(jitter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_exponential_steps_and_stable_jitter() {
        let jitter = retry_delay("stable-id", 1) - Duration::from_secs(1);
        for (attempt, seconds) in [1, 2, 4, 8, 16, 30].into_iter().enumerate() {
            assert_eq!(
                retry_delay("stable-id", attempt as u32 + 1),
                Duration::from_secs(seconds) + jitter
            );
        }
        assert_eq!(
            retry_delay("stable-id", 20),
            Duration::from_secs(30) + jitter
        );
    }

    #[test]
    fn classifies_alert_kinds_for_dialog() {
        let cases = [
            (
                "channel 2: open failed: connect failed: Connection refused",
                AlertKind::Forward(ForwardFailure::TargetConnect),
            ),
            (
                "ssh: connect to host example.test port 22: Connection refused",
                AlertKind::SshUnreachable,
            ),
            ("connect failed", AlertKind::NetworkError),
            ("Connection timed out", AlertKind::SshUnreachable),
            ("No route to host", AlertKind::SshUnreachable),
            ("Connection reset by peer", AlertKind::SshUnreachable),
            (
                "Permission denied (publickey,password).",
                AlertKind::SshUnreachable,
            ),
            ("Host key verification failed", AlertKind::SshUnreachable),
            (
                "Temporary failure in name resolution",
                AlertKind::SshUnreachable,
            ),
            (
                "kex_exchange_identification: read: Connection reset",
                AlertKind::SshUnreachable,
            ),
            ("ssh: unexpected failure", AlertKind::NetworkError),
        ];
        for (message, expected) in cases {
            assert_eq!(alert_kind(message), expected, "{message}");
        }
        assert_eq!(alert_kind("x").as_str(), "networkError");
        assert_eq!(
            AlertKind::Forward(ForwardFailure::TargetConnect).as_str(),
            "remoteServiceDown"
        );
        assert_eq!(AlertKind::SshUnreachable.as_str(), "sshUnreachable");
    }

    #[test]
    fn separates_binding_policy_channel_and_fresh_disconnect() {
        for (message, wire) in [
            (
                "remote port forwarding failed for listen port 8080",
                "remoteBindFailed",
            ),
            (
                "debug1: remote forward failure for: listen 127.0.0.1:8080",
                "remoteBindFailed",
            ),
            ("bind [::1]:8080: Permission denied", "localBindFailed"),
            (
                "local address 127.0.0.1:80 is already in use or cannot be bound",
                "localBindFailed",
            ),
            ("port forwarding is disabled", "forwardingDenied"),
            (
                "channel 0: open failed: administratively prohibited: open failed\nstdio forwarding failed",
                "forwardingDenied",
            ),
            (
                "channel 1: open failed: reason unknown",
                "channelOpenFailed",
            ),
            ("channel open failed", "channelOpenFailed"),
            (
                "channel 2: open failed: connect failed: Name or service not known",
                "remoteServiceDown",
            ),
            (
                "channel 1: open failed: administratively prohibited: open failed\nConnection reset by peer",
                "sshUnreachable",
            ),
        ] {
            assert_eq!(alert_kind(message).as_str(), wire, "{message}");
        }
    }

    #[test]
    fn keeps_the_jump_channel_cause_through_the_outer_ssh_teardown() {
        let denied = "channel 0: open failed: administratively prohibited: ";
        let close = "kex_exchange_identification: Connection closed by remote host\r\n\
                     Connection closed by UNKNOWN port 65535";
        for (cause, expected) in [
            (denied, "forwardingDenied"),
            (
                "channel 0: open failed: connect failed: Connection refused",
                "remoteServiceDown",
            ),
            (
                "channel 0: open failed: unknown channel type",
                "channelOpenFailed",
            ),
        ] {
            let error = format!("{cause}\r\nstdio forwarding failed\r\n{close}");
            assert_eq!(alert_kind(&error).as_str(), expected);
        }
        for error in [
            close.to_owned(),
            format!("{denied}\n{close}"),
            format!("{denied}\nstdio forwarding failed\nConnection reset by peer"),
            format!("Permission denied (publickey).\n{close}"),
        ] {
            assert_eq!(alert_kind(&error), AlertKind::SshUnreachable, "{error}");
        }
    }

    #[test]
    fn classifies_error_for_stage_by_context() {
        let historical_channel_rejection =
            "channel 2: open failed: administratively prohibited: open failed";
        assert_eq!(
            classify_error_for_stage(historical_channel_rejection, ErrorStage::Running),
            ErrorClass::Transient
        );
        assert_eq!(
            classify_error_for_stage(historical_channel_rejection, ErrorStage::Startup),
            ErrorClass::Permanent
        );
        for stage in [ErrorStage::Startup, ErrorStage::Running] {
            assert_eq!(
                classify_error_for_stage("Host key verification failed.", stage),
                ErrorClass::Permanent
            );
        }
    }

    #[test]
    fn classifies_known_errors_without_treating_password_prompts_as_permanent() {
        let cases = [
            (
                "Permission denied (publickey,password).",
                ErrorClass::Permanent,
            ),
            ("Authentication failed", ErrorClass::Permanent),
            (
                "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!",
                ErrorClass::Permanent,
            ),
            ("Host key verification failed", ErrorClass::Permanent),
            (
                "Warning: Permanently added 'host' to the list of known hosts. Connection reset by peer",
                ErrorClass::Transient,
            ),
            ("Bad forwarding specification", ErrorClass::Permanent),
            ("bind: Address already in use", ErrorClass::Permanent),
            (
                "local port 127.0.0.1:8080 is already in use or cannot be bound",
                ErrorClass::Permanent,
            ),
            // 反向转发的远端绑定失败：ExitOnForwardFailure=yes 下进程直接退出，
            // 重试只会重复同一个失败，必须判为永久错误立即暂停。
            (
                "Error: remote port forwarding failed for listen port 8080",
                ErrorClass::Permanent,
            ),
            (
                "administratively prohibited: open failed",
                ErrorClass::Permanent,
            ),
            ("invalid private key", ErrorClass::Permanent),
            ("incorrect password", ErrorClass::Permanent),
            ("user@host's password:", ErrorClass::Transient),
            ("Connection refused", ErrorClass::Transient),
            ("Connection timed out", ErrorClass::Transient),
            ("Connection reset by peer", ErrorClass::Transient),
            ("No route to host", ErrorClass::Transient),
            (
                "Temporary failure in name resolution",
                ErrorClass::Transient,
            ),
            ("Connection closed by remote host", ErrorClass::Transient),
            ("unexpected ssh failure", ErrorClass::Transient),
        ];
        for (message, expected) in cases {
            assert_eq!(classify_error(message), expected, "{message}");
        }
    }
}
