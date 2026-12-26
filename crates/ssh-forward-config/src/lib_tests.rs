use super::*;

fn scratch_path(name: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time is after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "ssh-forward-config-test-{}-{nonce}-{name}",
        std::process::id()
    ))
}

fn sample_tunnel() -> Tunnel {
    Tunnel {
        id: "11111111-1111-1111-1111-111111111111".into(),
        name: "database".into(),
        host_id: "missing".into(),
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
    }
}

fn sample_password_host() -> Host {
    Host {
        id: "22222222-2222-2222-2222-222222222222".into(),
        name: "password-host".into(),
        hostname: "example.test".into(),
        port: 22,
        username: "alice".into(),
        auth: Auth {
            kind: AuthType::Password,
            private_key: None,
            credential_id: None,
            encrypted_password: Some("encrypted-value".into()),
        },
        jump_host_id: None,
        proxy_command: None,
        identities_only: None,
        certificate_file: None,
        compression: None,
        custom_options: Vec::new(),
        enabled: true,
    }
}

#[test]
fn default_config_is_valid() {
    validate(&Config::default()).unwrap();
}

#[test]
fn tunnel_requires_an_existing_host() {
    let mut config = Config::default();
    config.tunnels.push(sample_tunnel());
    assert!(validate(&config).is_err());
}

#[test]
fn password_authentication_requires_an_encrypted_value() {
    let mut config = Config::default();
    config.hosts.push(sample_password_host());
    validate(&config).unwrap();
    let encoded = serde_json::to_string(&config).unwrap();
    assert!(encoded.contains("encrypted_password"));
    assert!(!encoded.contains("secret-value"));
}

#[test]
fn legacy_password_credential_remains_loadable_for_migration() {
    let mut config = Config::default();
    let mut host = sample_password_host();
    host.id = "33333333-3333-3333-3333-333333333333".into();
    host.name = "legacy-password-host".into();
    host.auth.encrypted_password = None;
    host.auth.credential_id = Some("legacy-credential".into());
    config.hosts.push(host);
    validate(&config).unwrap();
}

#[test]
fn migrates_v1_accepting_policy_to_accept_new() {
    let path = scratch_path("migrate-accept-new.json");
    fs::write(
        &path,
        r#"{"version":1,"settings":{"strict_host_key_checking":true,"connect_timeout_seconds":7},"hosts":[],"tunnels":[]}"#,
    )
    .unwrap();

    let config = load(&path).unwrap();
    assert_eq!(config.version, CONFIG_VERSION);
    assert_eq!(config.settings.host_key_policy, HostKeyPolicy::AcceptNew);
    assert_eq!(config.settings.connect_timeout_seconds, 7);
    let _ = fs::remove_file(&path);
}

#[test]
fn migrates_v1_disabled_policy_to_insecure() {
    let path = scratch_path("migrate-insecure.json");
    fs::write(
        &path,
        r#"{"version":1,"settings":{"strict_host_key_checking":false},"hosts":[],"tunnels":[]}"#,
    )
    .unwrap();

    let config = load(&path).unwrap();
    assert_eq!(config.settings.host_key_policy, HostKeyPolicy::Insecure);
    let _ = fs::remove_file(&path);
}

#[test]
fn rejects_configuration_from_a_newer_build() {
    let path = scratch_path("future-version.json");
    fs::write(
        &path,
        format!(
            r#"{{"version":{},"settings":{{}},"hosts":[],"tunnels":[]}}"#,
            CONFIG_VERSION + 1
        ),
    )
    .unwrap();

    let error = load(&path).unwrap_err();
    assert!(matches!(error, ConfigError::UnsupportedVersion { .. }));
    let _ = fs::remove_file(&path);
}

#[test]
fn rejects_invalid_version_types_instead_of_migrating_them() {
    for (name, version) in [
        ("string", r#""2""#),
        ("null", "null"),
        ("zero", "0"),
        ("negative", "-1"),
        ("fraction", "1.5"),
    ] {
        let path = scratch_path(&format!("version-{name}.json"));
        fs::write(
            &path,
            format!(r#"{{"version":{version},"settings":{{}},"hosts":[],"tunnels":[]}}"#),
        )
        .unwrap();
        assert!(matches!(load(&path), Err(ConfigError::Validation(_))));
        let _ = fs::remove_file(&path);
    }
}

#[test]
fn round_trips_through_lock_guarded_write() {
    let path = scratch_path("locked.json");
    {
        let _guard = ConfigLock::acquire(&path).unwrap();
        let mut config = load(&path).unwrap();
        config.hosts.push(sample_password_host());
        save(&path, &config).unwrap();
    }

    let reloaded = load(&path).unwrap();
    assert_eq!(reloaded.hosts.len(), 1);
    assert_eq!(reloaded.hosts[0].name, "password-host");

    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(lock_path(&path));
}

#[test]
fn save_with_baseline_rejects_external_modification_before_replace() {
    let path = scratch_path("baseline-conflict.json");
    save(&path, &Config::default()).unwrap();
    let mut external = Config::default();
    external.hosts.push(sample_password_host());
    save(&path, &external).unwrap();

    let err = save_with_baseline(&path, &Config::default(), Some(b"stale-bytes")).unwrap_err();
    assert!(matches!(err, ConfigError::Write { .. }));
    assert_eq!(load(&path).unwrap().hosts.len(), 1);

    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(lock_path(&path));
}

#[test]
fn save_with_condition_must_not_exist_rejects_existing_file() {
    let path = scratch_path("must-not-exist.json");
    let mut external = Config::default();
    external.hosts.push(sample_password_host());
    save(&path, &external).unwrap();

    let err =
        save_with_condition(&path, &Config::default(), SaveCondition::MustNotExist).unwrap_err();
    assert!(matches!(err, ConfigError::Write { .. }));
    assert_eq!(load(&path).unwrap().hosts.len(), 1);

    let _ = fs::remove_file(&path);
}

fn host_named(name: &str) -> Host {
    Host {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.into(),
        ..sample_password_host()
    }
}

#[test]
fn concurrent_locked_writers_do_not_lose_updates() {
    use std::sync::{Arc, Barrier};

    const WRITERS: usize = 8;

    let path = scratch_path("concurrent.json");
    {
        let _guard = ConfigLock::acquire(&path).unwrap();
        save(&path, &Config::default()).unwrap();
    }

    let barrier = Arc::new(Barrier::new(WRITERS));
    let handles: Vec<_> = (0..WRITERS)
        .map(|index| {
            let path = path.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                let _guard = ConfigLock::acquire(&path).expect("获取配置锁失败");
                let mut config = load(&path).expect("读取配置失败");
                config
                    .hosts
                    .push(host_named(&format!("concurrent-{index}")));
                save(&path, &config).expect("写入配置失败");
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("写入线程发生 panic");
    }

    let config = load(&path).unwrap();
    assert_eq!(
        config.hosts.len(),
        WRITERS,
        "并发写入丢失了更新：期望 {WRITERS} 个主机，实际 {}",
        config.hosts.len()
    );

    let mut actual: Vec<&str> = config.hosts.iter().map(|host| host.name.as_str()).collect();
    actual.sort_unstable();
    let mut expected: Vec<String> = (0..WRITERS)
        .map(|index| format!("concurrent-{index}"))
        .collect();
    expected.sort_unstable();
    assert_eq!(
        actual,
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );

    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(lock_path(&path));
}
