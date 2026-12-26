use super::*;
use crate::{Auth, Endpoint, Host, Settings, Tunnel};

fn host(id: &str, name: &str) -> Host {
    Host {
        id: id.into(),
        name: name.into(),
        hostname: "example.test".into(),
        port: 22,
        username: "alice".into(),
        auth: Auth::default(),
        jump_host_id: None,
        proxy_command: None,
        identities_only: None,
        certificate_file: None,
        compression: None,
        custom_options: Vec::new(),
        enabled: true,
    }
}

fn config(hosts: Vec<Host>, tunnels: Vec<Tunnel>) -> Config {
    Config {
        version: CONFIG_VERSION,
        settings: Settings::default(),
        hosts,
        tunnels,
    }
}

#[test]
fn rejects_duplicate_names_and_non_uuid_ids() {
    let first = host("11111111-1111-1111-1111-111111111111", "same");
    let second = host("22222222-2222-2222-2222-222222222222", "same");
    assert!(validate(&config(vec![first.clone(), second], vec![])).is_err());
    assert!(
        validate(&config(
            vec![Host {
                id: "invalid".into(),
                ..first
            }],
            vec![]
        ))
        .is_err()
    );
    let target = host("33333333-3333-3333-3333-333333333333", "target");
    let tunnel = Tunnel {
        id: "44444444-4444-4444-4444-444444444444".into(),
        name: "same".into(),
        host_id: target.id.clone(),
        kind: TunnelType::Dynamic,
        local: Endpoint::localhost(1080),
        remote: None,
        gateway_ports: false,
        custom_options: Vec::new(),
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    };
    let duplicate = Tunnel {
        id: "55555555-5555-5555-5555-555555555555".into(),
        ..tunnel.clone()
    };
    assert!(validate(&config(vec![target], vec![tunnel, duplicate])).is_err());
}

#[test]
fn remote_targets_may_use_lan_addresses_but_dynamic_remote_is_rejected() {
    let host = host("11111111-1111-1111-1111-111111111111", "target");
    let mut tunnel = Tunnel {
        id: "22222222-2222-2222-2222-222222222222".into(),
        name: "remote".into(),
        host_id: host.id.clone(),
        kind: TunnelType::Remote,
        local: Endpoint {
            host: "192.168.1.20".into(),
            port: 80,
        },
        remote: Some(Endpoint::localhost(8080)),
        gateway_ports: false,
        custom_options: Vec::new(),
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    };
    validate(&config(vec![host.clone()], vec![tunnel.clone()])).unwrap();
    tunnel.kind = TunnelType::Dynamic;
    assert!(validate(&config(vec![host], vec![tunnel])).is_err());
}

#[test]
fn rejects_jump_cycles_disabled_jumps_and_proxy_conflicts() {
    let mut first = host("11111111-1111-1111-1111-111111111111", "first");
    let mut second = host("22222222-2222-2222-2222-222222222222", "second");
    first.jump_host_id = Some(second.id.clone());
    second.jump_host_id = Some(first.id.clone());
    assert!(validate(&config(vec![first.clone(), second.clone()], vec![])).is_err());
    second.jump_host_id = None;
    second.enabled = false;
    assert!(validate(&config(vec![first.clone(), second.clone()], vec![])).is_err());
    second.enabled = true;
    first.proxy_command = Some("ssh proxy".into());
    assert!(validate(&config(vec![first, second], vec![])).is_err());
}

#[test]
fn rejects_multi_level_jumps_and_managed_custom_options() {
    let mut first = host("11111111-1111-1111-1111-111111111111", "first");
    let mut second = host("22222222-2222-2222-2222-222222222222", "second");
    let third = host("33333333-3333-3333-3333-333333333333", "third");
    first.jump_host_id = Some(second.id.clone());
    second.jump_host_id = Some(third.id.clone());
    assert!(validate(&config(vec![first, second, third], vec![])).is_err());
    let mut owner = host("44444444-4444-4444-4444-444444444444", "owner");
    owner.custom_options = vec!["LocalForward=127.0.0.1:1 example:1".into()];
    assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
    owner.custom_options = vec!["ProxyCommand\tcalc.exe".into()];
    assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
    owner.custom_options = vec!["LocalCommand=whoami".into()];
    assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
    owner.custom_options = vec!["KnownHostsCommand=whoami".into()];
    assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
    owner.custom_options = vec!["PKCS11Provider=C:\\evil.dll".into()];
    assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
    owner.custom_options = vec!["Compression=no\nProxyCommand=calc".into()];
    assert!(validate(&config(vec![owner.clone()], vec![])).is_err());
    owner.custom_options = vec!["Compression=no".into()];
    validate(&config(vec![owner], vec![])).unwrap();
}

#[test]
fn detects_equivalent_listen_addresses_conservatively() {
    assert!(listen_addresses_conflict("localhost", "127.0.0.1"));
    assert!(listen_addresses_conflict("LOCALHOST", "::1"));
    assert!(listen_addresses_conflict("[::1]", "::1"));
    assert!(listen_addresses_conflict("::", "[::1]"));
    assert!(listen_addresses_conflict("0.0.0.0", "127.0.0.1"));
    assert!(!listen_addresses_conflict("0.0.0.0", "::1"));
    assert!(!listen_addresses_conflict("::", "127.0.0.1"));
    assert!(!listen_addresses_conflict("127.0.0.1", "192.168.1.20"));
}

#[test]
fn accepts_any_valid_bind_ip_and_localhost() {
    for address in [
        "127.0.0.1",
        "::1",
        "localhost",
        "0.0.0.0",
        "::",
        "192.168.1.20",
        "10.0.0.5",
        "fe80::1",
        "[::1]",
    ] {
        assert!(is_supported_bind_address(address), "{address}");
    }
    for address in [
        "",
        "example.test",
        "host:80",
        "999.1.1.1",
        "192.168.1.20/24",
    ] {
        assert!(!is_supported_bind_address(address), "{address}");
    }
}

#[test]
fn ipv6_address_forms_conflict_when_canonically_equivalent() {
    assert!(listen_addresses_conflict(
        "2001:db8::1",
        "2001:0db8:0:0:0:0:0:1"
    ));
    assert!(listen_addresses_conflict("0:0:0:0:0:0:0:0", "::1"));

    let target = host("11111111-1111-1111-1111-111111111111", "target");
    let base = Tunnel {
        id: "22222222-2222-2222-2222-222222222222".into(),
        name: "short".into(),
        host_id: target.id.clone(),
        kind: TunnelType::Dynamic,
        local: Endpoint {
            host: "2001:db8::1".into(),
            port: 18080,
        },
        remote: None,
        gateway_ports: false,
        custom_options: Vec::new(),
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    };
    let expanded = Tunnel {
        id: "33333333-3333-3333-3333-333333333333".into(),
        name: "expanded".into(),
        local: Endpoint {
            host: "2001:0db8:0:0:0:0:0:1".into(),
            ..base.local.clone()
        },
        ..base.clone()
    };
    assert!(validate(&config(vec![target.clone()], vec![base.clone(), expanded])).is_err());

    let unspecified = Tunnel {
        id: "44444444-4444-4444-4444-444444444444".into(),
        name: "unspecified".into(),
        local: Endpoint {
            host: "0:0:0:0:0:0:0:0".into(),
            port: 18081,
        },
        ..base.clone()
    };
    let loopback = Tunnel {
        id: "55555555-5555-5555-5555-555555555555".into(),
        name: "loopback".into(),
        local: Endpoint {
            host: "::1".into(),
            port: 18081,
        },
        ..base
    };
    assert!(validate(&config(vec![target], vec![unspecified, loopback])).is_err());
}

#[test]
fn wildcard_listen_addresses_conflict_with_same_family_addresses() {
    assert!(listen_addresses_conflict("0.0.0.0", "192.168.1.20"));
    assert!(listen_addresses_conflict("192.168.1.20", "0.0.0.0"));
    assert!(listen_addresses_conflict("::", "fe80::1"));
    assert!(listen_addresses_conflict("[2001:db8::1]", "::"));
    assert!(!listen_addresses_conflict("[::]", "192.168.1.20"));
    assert!(!listen_addresses_conflict("192.168.1.20", "192.168.1.21"));
}

#[test]
fn local_tunnels_accept_arbitrary_bind_addresses() {
    let host = host("11111111-1111-1111-1111-111111111111", "target");
    let tunnel = Tunnel {
        id: "22222222-2222-2222-2222-222222222222".into(),
        name: "local-lan".into(),
        host_id: host.id.clone(),
        kind: TunnelType::Local,
        local: Endpoint {
            host: "192.168.1.20".into(),
            port: 13306,
        },
        remote: Some(Endpoint::localhost(3306)),
        gateway_ports: false,
        custom_options: Vec::new(),
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    };
    validate(&config(vec![host.clone()], vec![tunnel.clone()])).unwrap();

    let mut ipv6 = tunnel.clone();
    ipv6.local.host = "fe80::1".into();
    validate(&config(vec![host.clone()], vec![ipv6])).unwrap();

    let mut bad = tunnel;
    bad.id = "33333333-3333-3333-3333-333333333333".into();
    bad.name = "local-bad".into();
    bad.local.host = "not-an-ip".into();
    assert!(validate(&config(vec![host], vec![bad])).is_err());
}

#[test]
fn rejects_option_like_or_whitespace_host_tokens() {
    let mut bad_host = host("11111111-1111-1111-1111-111111111111", "bad");
    bad_host.hostname = "-oProxyCommand=calc".into();
    assert!(validate(&config(vec![bad_host.clone()], vec![])).is_err());
    bad_host.hostname = "example.test".into();
    bad_host.username = "-alice".into();
    assert!(validate(&config(vec![bad_host.clone()], vec![])).is_err());
    bad_host.username = "alice bob".into();
    assert!(validate(&config(vec![bad_host], vec![])).is_err());
}

#[test]
fn rejects_newly_disabled_custom_options() {
    for option in [
        "HostName=evil.test",
        "HostKeyAlias=spoofed",
        "User=root",
        "Port=2222",
        "ProxyJump=bastion",
    ] {
        assert!(
            validate_custom_options(&[option.into()]).is_err(),
            "{option}"
        );
        let mut owner = host("11111111-1111-1111-1111-111111111111", "owner");
        owner.custom_options = vec![option.into()];
        assert!(validate(&config(vec![owner], vec![])).is_err(), "{option}");
    }
    assert!(validate_custom_options(&["Compression=no".into()]).is_ok());
}

#[test]
fn rejects_enabled_local_and_dynamic_tunnels_sharing_listen_port() {
    let target = host("11111111-1111-1111-1111-111111111111", "target");
    let local = Tunnel {
        id: "22222222-2222-2222-2222-222222222222".into(),
        name: "local".into(),
        host_id: target.id.clone(),
        kind: TunnelType::Local,
        local: Endpoint::localhost(13306),
        remote: Some(Endpoint::localhost(3306)),
        gateway_ports: false,
        custom_options: Vec::new(),
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    };
    let dynamic = Tunnel {
        id: "33333333-3333-3333-3333-333333333333".into(),
        name: "dynamic".into(),
        host_id: target.id.clone(),
        kind: TunnelType::Dynamic,
        local: Endpoint {
            host: "127.0.0.1".into(),
            port: 13306,
        },
        remote: None,
        gateway_ports: false,
        custom_options: Vec::new(),
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    };
    assert!(
        validate(&config(
            vec![target.clone()],
            vec![local.clone(), dynamic.clone()]
        ))
        .is_err()
    );

    let mut disabled = dynamic.clone();
    disabled.enabled = false;
    validate(&config(vec![target.clone()], vec![local.clone(), disabled])).unwrap();

    let mut remote = dynamic;
    remote.kind = TunnelType::Remote;
    remote.local.host = "0.0.0.0".into();
    remote.remote = Some(Endpoint::localhost(8080));
    validate(&config(vec![target], vec![local, remote])).unwrap();
}
