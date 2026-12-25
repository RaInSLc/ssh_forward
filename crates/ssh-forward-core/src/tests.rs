use super::*;
use ssh_forward_config::{AuthType, HostKeyPolicy};

fn scratch_path(name: &str) -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time is after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "ssh-forward-core-test-{}-{nonce}-{name}",
        std::process::id()
    ))
}

fn host_draft(name: &str) -> HostDraft {
    HostDraft {
        name: name.into(),
        hostname: "example.test".into(),
        port: 22,
        username: "alice".into(),
        auth: AuthInput::SshAgent,
        jump_host_id: None,
        proxy_command: None,
        identities_only: None,
        certificate_file: None,
        compression: None,
        custom_options: Vec::new(),
        enabled: true,
    }
}

fn tunnel_draft(name: &str, host_name: &str) -> TunnelDraft {
    TunnelDraft {
        name: name.into(),
        host_name: host_name.into(),
        kind: TunnelType::Local,
        local: Endpoint::localhost(18080),
        remote: Some(Endpoint::localhost(80)),
        gateway_ports: false,
        custom_options: Vec::new(),
        auto_start: false,
        auto_reconnect: true,
        auto_open_browser: false,
        browser_path: None,
        enabled: true,
    }
}

#[test]
fn disabled_tunnel_does_not_reserve_its_local_port() {
    let path = scratch_path("disabled-port.json");
    upsert_host(&path, None, host_draft("alpha")).unwrap();
    let mut existing = tunnel_draft("existing", "alpha");
    existing.enabled = false;
    upsert_tunnel(&path, None, existing).unwrap();
    upsert_tunnel(&path, None, tunnel_draft("second", "alpha")).unwrap();
    let mut enable = tunnel_draft("existing", "alpha");
    enable.enabled = true;
    assert!(matches!(
        upsert_tunnel(&path, Some("existing"), enable),
        Err(CoreError::Conflict(_))
    ));
    let _ = std::fs::remove_file(path);
}

#[test]
fn creates_and_updates_a_host_without_touching_its_id() {
    let path = scratch_path("host.json");
    let created = upsert_host(&path, None, host_draft("alpha")).unwrap();
    let jump = upsert_host(&path, None, host_draft("beta")).unwrap();
    let mut draft = host_draft("alpha");
    draft.port = 2200;
    draft.jump_host_id = Some(jump.id.clone());
    let updated = upsert_host(&path, Some("alpha"), draft).unwrap();
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.port, 2200);
    assert_eq!(updated.jump_host_id.as_deref(), Some(jump.id.as_str()));
    let mut disabled = host_draft("alpha");
    disabled.enabled = false;
    let disabled = upsert_host(&path, Some("alpha"), disabled).unwrap();
    assert!(!disabled.enabled);
    let config = load(&path).unwrap();
    let alpha = config
        .hosts
        .iter()
        .find(|host| host.name == "alpha")
        .unwrap();
    assert_eq!(alpha.id, created.id);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn rejects_a_duplicate_host_name_on_create() {
    let path = scratch_path("duplicate.json");
    upsert_host(&path, None, host_draft("alpha")).unwrap();
    let error = upsert_host(&path, None, host_draft("alpha")).unwrap_err();
    assert!(matches!(error, CoreError::AlreadyExists(_)));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn rejects_equivalent_local_listen_addresses_on_upsert() {
    let path = scratch_path("listen-conflict.json");
    upsert_host(&path, None, host_draft("alpha")).unwrap();
    upsert_tunnel(&path, None, tunnel_draft("existing", "alpha")).unwrap();
    let mut draft = tunnel_draft("new", "alpha");
    draft.kind = TunnelType::Dynamic;
    draft.local.host = "127.0.0.1".into();
    draft.remote = None;
    let result = upsert_tunnel(&path, None, draft);
    assert!(matches!(result, Err(CoreError::Conflict(_))));
    let _ = std::fs::remove_file(path);
}

fn password_host_with_name(path: &std::path::Path, name: &str) {
    let mut draft = host_draft(name);
    draft.auth = AuthInput::Password {
        encrypted_password: Some("cipher-text".into()),
    };
    upsert_host(path, None, draft).unwrap();
}

fn password_edit_without_password(name: &str) -> HostDraft {
    let mut edit = host_draft(name);
    edit.auth = AuthInput::Password {
        encrypted_password: None,
    };
    edit
}

#[test]
fn keeps_the_stored_password_when_only_the_display_name_changes() {
    let path = scratch_path("password-rename.json");
    password_host_with_name(&path, "alpha");
    let edit = password_edit_without_password("alpha-renamed");
    let updated = upsert_host(&path, Some("alpha"), edit).unwrap();
    assert_eq!(updated.name, "alpha-renamed");
    assert_eq!(updated.auth.kind, AuthType::Password);
    assert_eq!(
        updated.auth.encrypted_password.as_deref(),
        Some("cipher-text")
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn rejects_reusing_stored_password_after_hostname_changes() {
    let path = scratch_path("password-hostname.json");
    password_host_with_name(&path, "alpha");
    let mut edit = password_edit_without_password("alpha");
    edit.hostname = "other.test".into();
    assert!(matches!(
        upsert_host(&path, Some("alpha"), edit),
        Err(CoreError::CredentialMissing(_))
    ));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn rejects_reusing_stored_password_after_port_changes() {
    let path = scratch_path("password-port.json");
    password_host_with_name(&path, "alpha");
    let mut edit = password_edit_without_password("alpha");
    edit.port = 2222;
    assert!(matches!(
        upsert_host(&path, Some("alpha"), edit),
        Err(CoreError::CredentialMissing(_))
    ));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn rejects_reusing_stored_password_after_username_changes() {
    let path = scratch_path("password-username.json");
    password_host_with_name(&path, "alpha");
    let mut edit = password_edit_without_password("alpha");
    edit.username = "bob".into();
    assert!(matches!(
        upsert_host(&path, Some("alpha"), edit),
        Err(CoreError::CredentialMissing(_))
    ));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn refuses_to_delete_a_host_that_still_has_tunnels() {
    let path = scratch_path("conflict.json");
    upsert_host(&path, None, host_draft("alpha")).unwrap();
    upsert_tunnel(&path, None, tunnel_draft("web", "alpha")).unwrap();
    assert!(matches!(
        remove_host(&path, "alpha"),
        Err(CoreError::Conflict(_))
    ));
    remove_tunnel(&path, "web").unwrap();
    remove_host(&path, "alpha").unwrap();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn updates_runtime_flags_from_the_tunnel_draft() {
    let path = scratch_path("tunnel.json");
    upsert_host(&path, None, host_draft("alpha")).unwrap();
    let created = upsert_tunnel(&path, None, tunnel_draft("web", "alpha")).unwrap();
    let mut draft = tunnel_draft("web", "alpha");
    draft.local = Endpoint::localhost(19090);
    draft.auto_start = true;
    draft.auto_reconnect = false;
    draft.enabled = false;
    let updated = upsert_tunnel(&path, Some("web"), draft).unwrap();
    assert_eq!(updated.id, created.id);
    assert!(updated.auto_start);
    assert!(!updated.auto_reconnect);
    assert!(!updated.enabled);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn reports_disabled_targets_distinctly() {
    let path = scratch_path("disabled.json");
    let mut draft = host_draft("alpha");
    draft.enabled = false;
    upsert_host(&path, None, draft).unwrap();
    let mut tunnel = tunnel_draft("web", "alpha");
    tunnel.kind = TunnelType::Dynamic;
    tunnel.remote = None;
    let created = upsert_tunnel(&path, None, tunnel).unwrap();
    let config = load(&path).unwrap();
    let error = match start_tunnel(&config, &created.name, StartOptions::default()) {
        Ok(_) => panic!("disabled host should be rejected before starting OpenSSH"),
        Err(error) => error,
    };
    assert!(matches!(error, CoreError::Disabled(_)));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn host_key_policy_default_is_accept_new() {
    assert_eq!(
        Config::default().settings.host_key_policy,
        HostKeyPolicy::AcceptNew
    );
}
