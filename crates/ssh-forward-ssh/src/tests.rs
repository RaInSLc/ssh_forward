use std::path::Path;

use ssh_forward_config::{
    Auth, AuthType, Endpoint, Host, HostKeyPolicy, Settings, Tunnel, TunnelType,
};

use crate::{ConnectionSpec, ForwardSpec, check_local_port, rotated_log_path};

fn spec<'a>(
    settings: &'a Settings,
    host: &'a Host,
    tunnel: &'a Tunnel,
    jump_host: Option<&'a Host>,
) -> ForwardSpec<'a> {
    ForwardSpec {
        settings,
        host,
        tunnel,
        jump_host,
        known_hosts: None,
        log_path: None,
    }
}

fn openssh_arguments(spec: &ForwardSpec<'_>) -> Vec<String> {
    let mut arguments = crate::arguments::forward_arguments(spec.tunnel);
    arguments.extend(crate::connection::connection_arguments(
        spec.settings,
        spec.host,
        spec.known_hosts,
        None,
        false,
        &spec.tunnel.custom_options,
    ));
    arguments
}

#[test]
fn ssh_and_sftp_consoles_use_distinct_port_options_and_no_tunnel_arguments() {
    let mut host = sample_host();
    host.hostname = "::1".into();
    host.port = 2233;
    host.username = "ops".into();
    host.compression = Some(true);
    host.auth.kind = AuthType::PrivateKey;
    host.auth.private_key = Some("path with spaces/target key".into());
    let settings = Settings {
        host_key_policy: HostKeyPolicy::Strict,
        ..Settings::default()
    };
    let spec = ConnectionSpec {
        settings: &settings,
        host: &host,
        jump_host: None,
        known_hosts: Some(Path::new("known hosts")),
    };
    let cmd = spec.prepare_sftp(Path::new("sftp")).unwrap();
    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
    let shell = spec.prepare_ssh_console(Path::new("ssh")).unwrap();
    let shell_args: Vec<_> = shell.get_args().map(|s| s.to_str().unwrap()).collect();
    assert_eq!(shell.get_program(), "ssh");
    assert_eq!(
        &shell_args[shell_args.len() - 4..],
        &["-p", "2233", "--", "ops@[::1]"]
    );
    assert_eq!(&shell_args[..shell_args.len() - 4], &args[..args.len() - 4]);
    for flag in [
        "-P",
        "-N",
        "-L",
        "-R",
        "-D",
        "-s",
        "-T",
        "sftp",
        "BatchMode=yes",
    ] {
        assert!(!shell_args.contains(&flag), "{flag}");
    }
    assert_eq!(cmd.get_program(), "sftp");
    assert_eq!(&args[args.len() - 4..], &["-P", "2233", "--", "ops@[::1]"]);
    for value in [
        "-C",
        "-i",
        "path with spaces/target key",
        "ControlPath=none",
        "ClearAllForwardings=yes",
        "StrictHostKeyChecking=yes",
        "UserKnownHostsFile=\"known hosts\"",
    ] {
        assert!(args.contains(&value), "{value}");
    }
    for flag in ["-N", "-D", "-L", "-R", "-p", "BatchMode=yes"] {
        assert!(!args.contains(&flag), "{flag}");
    }
}

#[test]
fn consoles_cannot_fall_back_to_direct_or_share_jump_identity() {
    let mut jump = sample_host();
    jump.id = "jump".into();
    jump.username = "gateway".into();
    jump.auth.kind = AuthType::PrivateKey;
    jump.auth.private_key = Some("jump key".into());
    let mut host = sample_host();
    host.jump_host_id = Some(jump.id.clone());
    host.auth.kind = AuthType::PrivateKey;
    host.auth.private_key = Some("target key".into());
    let settings = Settings::default();
    let spec = ConnectionSpec {
        settings: &settings,
        host: &host,
        jump_host: None,
        known_hosts: Some(Path::new("host keys")),
    };
    let program = Path::new("sftp");
    assert!(spec.prepare_sftp(program).is_err());
    assert!(spec.prepare_ssh_console(Path::new("ssh")).is_err());
    let spec = ConnectionSpec {
        jump_host: Some(&jump),
        ..spec
    };
    for cmd in [
        spec.prepare_sftp(program).unwrap(),
        spec.prepare_ssh_console(Path::new("ssh")).unwrap(),
    ] {
        check_jump_identity(cmd);
    }
    let mut disabled = jump.clone();
    disabled.enabled = false;
    let invalid = ConnectionSpec {
        jump_host: Some(&disabled),
        ..spec
    };
    assert!(invalid.prepare_sftp(program).is_err());
    assert!(invalid.prepare_ssh_console(Path::new("ssh")).is_err());
}

fn check_jump_identity(cmd: std::process::Command) {
    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
    assert!(args.contains(&"target key") && !args.contains(&"jump key"));
    assert!(args.iter().any(|a| a.starts_with("ProxyCommand=")));
    assert!(args.contains(&"StrictHostKeyChecking=accept-new"));
    let proxy = cmd
        .get_envs()
        .find(|(name, _)| *name == "SSH_FORWARD_PROXY_ARGS")
        .and_then(|(_, value)| value)
        .unwrap()
        .to_str()
        .unwrap();
    for expected in [
        "jump key",
        "gateway@",
        "StrictHostKeyChecking=accept-new",
        "host keys",
        "-W",
    ] {
        assert!(proxy.contains(expected), "{expected}");
    }
    assert!(!proxy.contains("target key"));
}

fn sample_host() -> Host {
    Host {
        id: "host-1".into(),
        name: "test".into(),
        hostname: "example.test".into(),
        port: 2222,
        username: "alice".into(),
        auth: Auth::default(),
        jump_host_id: None,
        proxy_command: None,
        identities_only: None,
        certificate_file: None,
        compression: None,
        custom_options: vec!["PubkeyAcceptedKeyTypes=+ssh-rsa".into()],
        enabled: true,
    }
}

fn sample_tunnel(host_id: &str) -> Tunnel {
    Tunnel {
        id: "tunnel-1".into(),
        name: "web".into(),
        host_id: host_id.into(),
        kind: TunnelType::Local,
        local: Endpoint::localhost(18080),
        remote: Some(Endpoint::localhost(8080)),
        gateway_ports: true,
        custom_options: vec![],
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    }
}

fn forward_value<'a>(args: &'a [String], flag: &str) -> &'a str {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
        .expect("forward flag should exist")
}

#[test]
fn builds_secure_local_forward_command() {
    let settings = Settings::default();
    let host = sample_host();
    let tunnel = sample_tunnel(&host.id);
    let args = openssh_arguments(&spec(&settings, &host, &tunnel, None));
    assert_eq!(forward_value(&args, "-L"), "127.0.0.1:18080:127.0.0.1:8080");
    assert!(args.contains(&"StrictHostKeyChecking=accept-new".into()));
    assert!(args.contains(&"-g".into()));
    assert_eq!(
        args.last_chunk::<2>(),
        Some(&["--".into(), "alice@example.test".into()])
    );
}

#[test]
fn formats_ipv6_for_local_dynamic_and_remote_forwards() {
    let settings = Settings::default();
    let host = sample_host();
    let mut tunnel = sample_tunnel(&host.id);
    tunnel.local = Endpoint {
        host: "::1".into(),
        port: 18080,
    };
    tunnel.remote = Some(Endpoint {
        host: "[2001:db8::10]".into(),
        port: 443,
    });
    let args = openssh_arguments(&spec(&settings, &host, &tunnel, None));
    assert_eq!(forward_value(&args, "-L"), "[::1]:18080:[2001:db8::10]:443");

    tunnel.kind = TunnelType::Dynamic;
    tunnel.remote = None;
    let args = openssh_arguments(&spec(&settings, &host, &tunnel, None));
    assert_eq!(forward_value(&args, "-D"), "[::1]:18080");

    tunnel.kind = TunnelType::Remote;
    tunnel.remote = Some(Endpoint {
        host: "2001:db8::20".into(),
        port: 8443,
    });
    let args = openssh_arguments(&spec(&settings, &host, &tunnel, None));
    assert_eq!(
        forward_value(&args, "-R"),
        "[2001:db8::20]:8443:[::1]:18080"
    );
}

#[test]
fn local_port_check_accepts_bracketed_and_unbracketed_ipv6() {
    let host = sample_host();
    for address in ["::1", "[::1]"] {
        let mut tunnel = sample_tunnel(&host.id);
        tunnel.local = Endpoint {
            host: address.into(),
            port: 0,
        };
        check_local_port(&tunnel).unwrap();
    }
}

#[test]
fn each_hop_receives_its_own_identity_and_host_key_policy() {
    let settings = Settings {
        host_key_policy: HostKeyPolicy::Strict,
        ..Settings::default()
    };
    let mut target = sample_host();
    target.hostname = "2001:db8::2".into();
    target.auth.kind = AuthType::PrivateKey;
    target.auth.private_key = Some("target key".into());
    let mut jump = sample_host();
    jump.hostname = "[2001:db8::1]".into();
    jump.username = "jump".into();
    jump.auth.kind = AuthType::PrivateKey;
    jump.auth.private_key = Some("jump key".into());
    jump.certificate_file = Some("jump-cert.pub".into());
    let spec = ConnectionSpec {
        settings: &settings,
        host: &target,
        jump_host: Some(&jump),
        known_hosts: Some(Path::new("known hosts")),
    };
    let prepared = spec.prepare(vec![], None, &[]).unwrap();
    let target_args: Vec<_> = prepared
        .get_args()
        .map(|arg| arg.to_string_lossy())
        .collect();
    assert!(
        target_args
            .iter()
            .any(|arg| arg.starts_with("ProxyCommand="))
    );
    assert!(target_args.iter().any(|arg| arg == "target key"));
    assert!(!target_args.iter().any(|arg| arg == "jump key"));
    assert_eq!(target_args.last().unwrap(), "alice@[2001:db8::2]");

    let jump_args = crate::jump::arguments(&spec, &jump);
    assert_eq!(forward_value(&jump_args, "-W"), "[2001:db8::2]:2222");
    assert_eq!(forward_value(&jump_args, "-i"), "jump key");
    assert!(jump_args.contains(&"CertificateFile=\"jump-cert.pub\"".into()));
    assert!(!jump_args.contains(&"target key".into()));
    assert_eq!(jump_args.last().unwrap(), "jump@[2001:db8::1]");
    for option in [
        "StrictHostKeyChecking=yes",
        "UserKnownHostsFile=\"known hosts\"",
    ] {
        assert!(target_args.iter().any(|arg| arg == option));
        assert!(jump_args.iter().any(|arg| arg == option));
    }
}

#[test]
fn password_auth_disables_public_key_attempts_and_limits_prompts() {
    let settings = Settings::default();
    let mut host = sample_host();
    host.auth.kind = AuthType::Password;
    let tunnel = sample_tunnel(&host.id);
    let args = openssh_arguments(&spec(&settings, &host, &tunnel, None));
    for expected in [
        "PreferredAuthentications=keyboard-interactive,password",
        "PubkeyAuthentication=no",
        "NumberOfPasswordPrompts=1",
    ] {
        assert!(args.contains(&expected.to_owned()));
    }
}

#[test]
fn maps_host_key_policy_and_known_hosts() {
    let host = sample_host();
    let tunnel = sample_tunnel(&host.id);
    for (policy, expected) in [
        (HostKeyPolicy::AcceptNew, "StrictHostKeyChecking=accept-new"),
        (HostKeyPolicy::Strict, "StrictHostKeyChecking=yes"),
        (HostKeyPolicy::Insecure, "StrictHostKeyChecking=no"),
    ] {
        let settings = Settings {
            host_key_policy: policy,
            ..Settings::default()
        };
        let mut request = spec(&settings, &host, &tunnel, None);
        request.known_hosts = Some(Path::new("private-known-hosts"));
        let args = openssh_arguments(&request);
        assert!(args.contains(&expected.into()));
        assert!(args.contains(&"UserKnownHostsFile=\"private-known-hosts\"".into()));
    }
}

#[test]
fn private_key_and_custom_options_are_preserved() {
    let settings = Settings::default();
    let mut host = sample_host();
    host.auth = Auth {
        kind: AuthType::PrivateKey,
        private_key: Some("key-file".into()),
        ..Auth::default()
    };
    let mut tunnel = sample_tunnel(&host.id);
    tunnel.custom_options = vec![" Compression=no ".into(), " ".into()];
    let args = openssh_arguments(&spec(&settings, &host, &tunnel, None));
    assert!(args.contains(&"IdentitiesOnly=yes".into()));
    assert!(args.windows(2).any(|pair| pair == ["-i", "key-file"]));
    assert!(args.contains(&"Compression=no".into()));
    assert!(!args.iter().any(String::is_empty));
}

#[test]
fn missing_remote_omits_local_and_remote_flags() {
    let settings = Settings::default();
    let host = sample_host();
    for kind in [TunnelType::Local, TunnelType::Remote] {
        let mut tunnel = sample_tunnel(&host.id);
        tunnel.kind = kind;
        tunnel.remote = None;
        let args = openssh_arguments(&spec(&settings, &host, &tunnel, None));
        assert!(
            !args
                .iter()
                .any(|argument| argument == "-L" || argument == "-R")
        );
    }
}

#[test]
fn rotated_path_appends_suffix() {
    assert_eq!(
        rotated_log_path(Path::new("tunnel.log")),
        Path::new("tunnel.log.1")
    );
}

#[test]
fn remote_forward_reports_success_only_for_the_requested_binding() {
    let host = sample_host();
    let mut tunnel = sample_tunnel(&host.id);
    tunnel.kind = TunnelType::Remote;
    let mut diagnostics = crate::logging::Diagnostics::new(None);
    diagnostics.expect_remote_forward(&tunnel);
    for line in [
        "debug1: remote forward success for: listen 127.0.0.1:1234, connect 127.0.0.1:18080",
        "debug1: remote forward failure for: listen 127.0.0.1:8080, connect 127.0.0.1:18080",
    ] {
        diagnostics.record(line);
        assert!(!diagnostics.remote_forward_confirmed());
    }
    diagnostics.record(
        "debug1: remote forward success for: listen 127.0.0.1:8080, connect 127.0.0.1:18080",
    );
    assert!(diagnostics.remote_forward_confirmed());
}

#[test]
fn local_forward_confirmation_matches_only_expected_port() {
    let host = sample_host();
    let tunnel = sample_tunnel(&host.id);
    let mut diagnostics = crate::logging::Diagnostics::new(None);
    diagnostics.expect_forward(&tunnel);
    for line in [
        "debug1: Local forwarding listening on 127.0.0.1 port 18081.",
        "debug1: Local forwarding listening on 127.0.0.1 port 180800.",
        "Local forwarding listening on 127.0.0.1 port 18080.",
        "debug1: Local forwarding listening on 127.0.0.1 port 18080. extra",
    ] {
        diagnostics.record(line);
        assert!(!diagnostics.local_forward_confirmed());
    }
    diagnostics.record("debug1: Local forwarding listening on 127.0.0.1 port 18080.");
    assert!(diagnostics.local_forward_confirmed());
}

#[test]
fn interactive_ssh_arguments_omit_batch_and_forwarding_and_never_leak_passwords() {
    let settings = Settings::default();
    let mut jump = sample_host();
    jump.id = "jump-id".into();
    jump.name = "bastion".into();
    jump.username = "ops".into();
    jump.hostname = "10.0.0.1".into();
    jump.port = 2222;

    let mut host = sample_host();
    host.auth.kind = AuthType::Password;
    host.auth.encrypted_password = Some("dpapi-secret-blob".into());
    host.jump_host_id = Some(jump.id.clone());

    let args = crate::interactive_ssh_arguments(
        &settings,
        &host,
        Some(&jump),
        Some(Path::new("z:/ssh_forward/known_hosts")),
    );
    assert!(!args.iter().any(|arg| arg == "-N"));
    assert!(!args.iter().any(|arg| arg.contains("BatchMode")));
    assert!(!args.iter().any(|arg| arg.contains("ExitOnForwardFailure")));
    assert!(!args.iter().any(|arg| arg.contains("dpapi-secret-blob")));
    assert!(args.iter().any(|arg| arg == "PubkeyAuthentication=no"));
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "-J" && pair[1] == "ops@10.0.0.1:2222")
    );
    assert!(
        args.iter()
            .any(|arg| arg.starts_with("UserKnownHostsFile="))
    );
    assert_eq!(args.last().map(String::as_str), Some("alice@example.test"));
}

#[test]
fn dual_stack_localhost_reports_listening_ip_and_bind_error() {
    let host = sample_host();
    let mut tunnel = sample_tunnel(&host.id);
    tunnel.local = Endpoint::localhost(18080);
    let mut diagnostics = crate::logging::Diagnostics::new(None);
    diagnostics.expect_forward(&tunnel);
    diagnostics.record("debug1: Local forwarding listening on 127.0.0.1 port 18080.");
    diagnostics.record("bind [::1]:18080: Cannot assign requested address");
    assert!(diagnostics.local_forward_confirmed());
    assert_eq!(
        diagnostics.local_listening_ips(),
        vec!["127.0.0.1".parse::<std::net::IpAddr>().unwrap()]
    );
    assert_eq!(
        diagnostics.local_bind_error().as_deref(),
        Some("bind [::1]:18080: Cannot assign requested address")
    );
}
