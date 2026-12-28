use super::*;
use crate::runtime::{RuntimeStore, SupervisorHealth};
use ssh_forward_config::save;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const HOST_ID: &str = "11111111-1111-1111-1111-111111111111";

struct Fixture {
    directory: PathBuf,
    state: AppState,
}

impl Fixture {
    fn new() -> Self {
        static TEST_SEQ: AtomicU64 = AtomicU64::new(1);
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/key-commit-tests")
            .join(format!(
                "{}-{}-{}",
                std::process::id(),
                TEST_SEQ.fetch_add(1, Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("test-key"), b"test-only-key-content").unwrap();
        let path = directory.join("config.json");
        let config: ssh_forward_config::Config = serde_json::from_value(serde_json::json!({
            "version": ssh_forward_config::CONFIG_VERSION,
            "hosts": [{"id": HOST_ID, "name": "test", "hostname": "example.test",
                "port": 22, "username": "user", "enabled": true,
                "auth": {"type": "password", "encrypted_password": "test-only-placeholder"}}],
            "tunnels": []
        }))
        .unwrap();
        save(&path, &config).unwrap();
        let state = AppState {
            config_path: Arc::new(Mutex::new(path)),
            config_operation: Arc::new(Mutex::new(())),
            runtime: Arc::new(Mutex::new(RuntimeStore::new())),
            shutdown: Arc::new(AtomicBool::new(false)),
            supervisor: Arc::new(Mutex::new(None)),
            start_workers: Arc::new(Mutex::new(Vec::new())),
            pending_starts: Arc::new(Mutex::new(VecDeque::new())),
            config_generation: Arc::new(AtomicU64::new(0)),
            auto_start_epoch: Arc::new(AtomicU64::new(0)),
            auto_start_cancelled_epoch: Arc::new(AtomicU64::new(0)),
            stop_epoch: Arc::new(AtomicU64::new(0)),
            supervisor_health: Arc::new(Mutex::new(SupervisorHealth {
                state: "stopped".into(),
                message: None,
            })),
            last_known_config: Arc::new(Mutex::new(None)),
            preferences_path: std::path::PathBuf::new(),
            approved_auto_start: Arc::new(Mutex::new(None)),
            config_seen_on_disk: Arc::new(AtomicBool::new(false)),
            tray_ready: Arc::new(AtomicBool::new(false)),
        };
        Self { directory, state }
    }

    fn path(&self) -> PathBuf {
        self.directory.join("config.json")
    }

    fn key_path(&self) -> String {
        self.directory.join("test-key").display().to_string()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn key() -> KeyInfo {
    KeyInfo {
        private_key_path: "test-key".into(),
        key_type: "ssh-ed25519".into(),
        fingerprint: "test-fingerprint".into(),
    }
}

#[test]
fn stable_verified_snapshot_commits_and_removes_password() {
    let fixture = Fixture::new();
    commit_key_with_verifier(
        &fixture.state,
        HOST_ID,
        &fixture.key_path(),
        true,
        |path, config, host, _| {
            assert_eq!(path, fixture.path());
            assert_eq!(host.hostname, "example.test");
            assert_eq!(config.hosts[0].id, HOST_ID);
            Ok(key())
        },
    )
    .unwrap();
    let config = load(&fixture.path()).unwrap();
    assert_eq!(config.hosts[0].auth.kind, AuthType::PrivateKey);
    assert!(config.hosts[0].auth.encrypted_password.is_none());
    assert_eq!(fixture.state.config_generation.load(Ordering::Acquire), 1);
}

#[test]
fn external_edit_during_verification_is_preserved_without_auth_commit() {
    for change_jump in [false, true] {
        let fixture = Fixture::new();
        let result = commit_key_with_verifier(
            &fixture.state,
            HOST_ID,
            &fixture.key_path(),
            true,
            |path, original, _, _| {
                let mut changed = original.clone();
                if change_jump {
                    // A proxy option is also connection context, even if hostname is unchanged.
                    changed.hosts[0].proxy_command = Some("test-proxy".into());
                } else {
                    changed.hosts[0].hostname = "changed.test".into();
                }
                save(path, &changed).unwrap();
                Ok(key())
            },
        );
        assert!(result.is_err());
        let current = load(&fixture.path()).unwrap();
        assert_eq!(current.hosts[0].auth.kind, AuthType::Password);
        assert!(current.hosts[0].auth.encrypted_password.is_some());
        assert_eq!(fixture.state.config_generation.load(Ordering::Acquire), 0);
        if change_jump {
            assert_eq!(
                current.hosts[0].proxy_command.as_deref(),
                Some("test-proxy")
            );
        } else {
            assert_eq!(current.hosts[0].hostname, "changed.test");
        }
    }
}

#[test]
fn config_switch_or_generation_change_rejects_stale_verification() {
    for switch_path in [false, true] {
        let fixture = Fixture::new();
        let other = fixture.directory.join("other.json");
        fs::copy(fixture.path(), &other).unwrap();
        let result = commit_key_with_verifier(
            &fixture.state,
            HOST_ID,
            &fixture.key_path(),
            true,
            |_, _, _, _| {
                if switch_path {
                    *fixture.state.config_path.lock().unwrap() = other.clone();
                } else {
                    fixture
                        .state
                        .config_generation
                        .fetch_add(1, Ordering::AcqRel);
                }
                Ok(key())
            },
        );
        assert!(result.is_err());
        for path in [fixture.path(), other] {
            assert_eq!(load(&path).unwrap().hosts[0].auth.kind, AuthType::Password);
        }
    }
}

#[test]
fn failed_verification_never_commits() {
    let fixture = Fixture::new();
    let result = commit_key_with_verifier(
        &fixture.state,
        HOST_ID,
        &fixture.key_path(),
        true,
        |_, _, _, _| Err("verification failed".into()),
    );
    assert!(matches!(result, Err(message) if message == "verification failed"));
    assert_eq!(
        load(&fixture.path()).unwrap().hosts[0].auth.kind,
        AuthType::Password
    );
}

#[test]
fn changed_or_removed_private_key_preserves_password_and_generation() {
    for remove in [false, true] {
        let fixture = Fixture::new();
        let key_path = fixture.key_path();
        let result =
            commit_key_with_verifier(&fixture.state, HOST_ID, &key_path, true, |_, _, _, _| {
                if remove {
                    fs::remove_file(&key_path).unwrap();
                } else {
                    fs::write(&key_path, b"replacement-key-content").unwrap();
                }
                Ok(key())
            });
        assert!(matches!(result, Err(message) if message.contains("私钥文件")));
        let config = load(&fixture.path()).unwrap();
        assert_eq!(config.hosts[0].auth.kind, AuthType::Password);
        assert!(config.hosts[0].auth.encrypted_password.is_some());
        assert_eq!(fixture.state.config_generation.load(Ordering::Acquire), 0);
    }
}
