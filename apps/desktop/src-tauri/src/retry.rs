use std::time::Duration;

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
    /// 对端服务丢失：SSH 连得上，但目标端口/服务不可达。
    RemoteServiceDown,
    /// SSH 无法连接：网络不通、超时、认证失败、Host Key 变更等。
    SshUnreachable,
    /// 其他网络异常：兜底分类（DNS 抖动、连接被重置等）。
    NetworkError,
}

impl AlertKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            AlertKind::RemoteServiceDown => "remoteServiceDown",
            AlertKind::SshUnreachable => "sshUnreachable",
            AlertKind::NetworkError => "networkError",
        }
    }
}

/// 对异常信息做弹窗用途的细分类。优先级：通道/远端服务失败 > SSH 无法连接 > 网络异常。
pub(crate) fn alert_kind(error: &str) -> AlertKind {
    let message = error.to_ascii_lowercase();
    let remote_service = [
        "channel open failed",
        "open failed: connect failed",
        "open failed",
        "administratively prohibited",
        "port forwarding is disabled",
        "remote port forwarding failed",
        "connect failed",
        "dial tcp",
    ];
    if remote_service
        .iter()
        .any(|keyword| message.contains(keyword))
    {
        return AlertKind::RemoteServiceDown;
    }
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
    if ssh_unreachable
        .iter()
        .any(|keyword| message.contains(keyword))
    {
        return AlertKind::SshUnreachable;
    }
    AlertKind::NetworkError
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
                AlertKind::RemoteServiceDown,
            ),
            (
                "ssh: connect to host example.test port 22: Connection refused",
                AlertKind::SshUnreachable,
            ),
            ("connect failed", AlertKind::RemoteServiceDown),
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
        assert_eq!(AlertKind::RemoteServiceDown.as_str(), "remoteServiceDown");
        assert_eq!(AlertKind::SshUnreachable.as_str(), "sshUnreachable");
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
