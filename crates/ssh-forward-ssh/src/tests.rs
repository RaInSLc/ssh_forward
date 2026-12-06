use std::path::Path;

use ssh_forward_config::{
    Auth, AuthType, Endpoint, Host, HostKeyPolicy, Settings, Tunnel, TunnelType,
};

use crate::{ForwardSpec, check_local_port, openssh_arguments, rotated_log_path};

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
        password: None,
        known_hosts: None,
        log_path: None,
    }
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
fn brackets_ipv6_ssh_and_jump_destinations_once() {
    let settings = Settings::default();
    let mut host = sample_host();
    host.hostname = "2001:db8::2".into();
    let mut jump = sample_host();
    jump.hostname = "[2001:db8::1]".into();
    jump.username = "jump".into();
    let tunnel = sample_tunnel(&host.id);
    let args = openssh_arguments(&spec(&settings, &host, &tunnel, Some(&jump)));
    assert!(
        args.windows(2)
            .any(|pair| pair == ["-J", "jump@[2001:db8::1]:2222"])
    );
    assert_eq!(args.last().map(String::as_str), Some("alice@[2001:db8::2]"));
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
        assert!(args.contains(&"UserKnownHostsFile=private-known-hosts".into()));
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
fn askpass_platform_behavior_is_explicit_and_raii_cleaned() {
    let prepared = crate::askpass::prepare(Some("secret"));
    #[cfg(windows)]
    {
        let script = prepared.unwrap().unwrap();
        let path = script.path().to_path_buf();
        assert!(path.exists());
        drop(script);
        assert!(!path.exists());
    }
    #[cfg(not(windows))]
    assert!(prepared.is_err());
}
