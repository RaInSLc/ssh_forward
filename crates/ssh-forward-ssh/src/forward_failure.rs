/// OpenSSH 的单行诊断。只描述已知失败阶段，不决定是否重试。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardFailure {
    Denied,
    RemoteBind,
    LocalBind,
    TargetConnect,
    ChannelOpen,
}

impl ForwardFailure {
    pub fn from_line(line: &str) -> Option<Self> {
        let message = line.to_ascii_lowercase();
        let has = |patterns: &[&str]| patterns.iter().any(|part| message.contains(part));
        if has(&[
            "administratively prohibited",
            "port forwarding is disabled",
            "port forwarding disabled",
            "forwarding request denied",
        ]) {
            Some(Self::Denied)
        } else if has(&[
            "remote port forwarding failed",
            "remote forward failure for:",
            "remote forwarding failed",
            "未在就绪窗口内收到远端端口绑定确认",
        ]) {
            Some(Self::RemoteBind)
        } else if has(&[
            "is already in use or cannot be bound",
            "cannot listen to port",
            "could not request local forwarding",
            "未在就绪窗口内确认监听",
            "被其他进程占用",
            "启用了地址复用",
        ]) || (message.contains("bind")
            && has(&[
                "address already in use",
                "address in use",
                "permission denied",
                "cannot assign requested address",
            ]))
        {
            Some(Self::LocalBind)
        } else if has(&[
            "open failed: connect failed",
            "connect_to ",
            "connect_to_address ",
        ]) && !message.contains("connect to host")
            && has(&["connect failed", "failed.", "failed:"])
        {
            Some(Self::TargetConnect)
        } else if has(&[
            "channel open failed",
            "open failed:",
            "stdio forwarding failed",
        ]) || message.trim() == "open failed"
        {
            Some(Self::ChannelOpen)
        } else {
            None
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Denied => "转发请求被拒绝",
            Self::RemoteBind => "远端绑定未成功",
            Self::LocalBind => "本地监听未成功",
            Self::TargetConnect => "转发目标连接失败",
            Self::ChannelOpen => "转发通道打开失败",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ForwardFailure::*;
    use crate::logging::Diagnostics;

    #[test]
    fn distinguishes_channel_failures_without_claiming_the_service_is_down() {
        let mut log = Diagnostics::default();
        for (line, kind) in [
            (
                "channel 1: open failed: connect failed: Connection refused",
                TargetConnect,
            ),
            (
                "channel 0: open failed: administratively prohibited: open failed",
                Denied,
            ),
            ("channel 4: open failed: unknown channel type", ChannelOpen),
            ("PORT FORWARDING IS DISABLED", Denied),
        ] {
            log.record(line);
            let warning = log.channel_warning().unwrap();
            assert!(warning.starts_with(kind.title()), "{warning}");
            assert!(warning.contains(line));
        }
        for _ in 0..6 {
            log.record("debug1: forwarding in progress");
        }
        assert!(log.channel_warning().is_none());
    }
}
