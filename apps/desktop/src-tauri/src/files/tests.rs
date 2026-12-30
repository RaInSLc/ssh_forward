use super::{
    directory,
    job::Job,
    session::{FileManager, Session},
};
use crate::runtime::AppState;
use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use uuid::Uuid;

pub(super) fn test_state() -> AppState {
    AppState {
        config_path: Arc::new(Mutex::new(std::path::PathBuf::new())),
        config_operation: Arc::new(Mutex::new(())),
        runtime: Arc::new(Mutex::new(crate::runtime::RuntimeStore::new())),
        shutdown: Arc::new(AtomicBool::new(false)),
        supervisor: Arc::new(Mutex::new(None)),
        start_workers: Arc::new(Mutex::new(Vec::new())),
        pending_starts: Arc::new(Mutex::new(std::collections::VecDeque::new())),
        config_generation: Arc::new(AtomicU64::new(1)),
        auto_start_epoch: Arc::new(AtomicU64::new(1)),
        auto_start_cancelled_epoch: Arc::new(AtomicU64::new(0)),
        stop_epoch: Arc::new(AtomicU64::new(0)),
        supervisor_health: Arc::new(Mutex::new(crate::runtime::SupervisorHealth {
            state: "running".into(),
            message: None,
        })),
        last_known_config: Arc::new(Mutex::new(None)),
        preferences_path: std::path::PathBuf::new(),
        approved_auto_start: Arc::new(Mutex::new(None)),
        config_seen_on_disk: Arc::new(AtomicBool::new(false)),
        tray_ready: Arc::new(AtomicBool::new(false)),
    }
}

#[test]
fn only_portable_single_names_cross_the_two_filesystems() {
    for name in ["报告 [2] #.txt", "a'b", ".env", "notes..v2", "A 1", "COM10"] {
        assert!(directory::safe_name(name).is_ok(), "{name}");
    }
    for name in [
        "",
        ".",
        "..",
        "a/b",
        r"..\file",
        "X:stream",
        r"\\server\share",
        "a\0b",
        "A\nB",
        "name.",
        "bad ",
        "CON",
        "aux.txt",
        "PRN.dat",
        "NUL.foo",
        "lpt2",
        "COM¹.txt",
        "CON .txt",
        "test|pipe",
        "x*y",
        "file?",
        "a<b",
    ] {
        assert!(directory::safe_name(name).is_err(), "{name}");
    }
    assert_eq!(directory::child("/", "folder"), "/folder");
    assert!(directory::remote_path("relative").is_err());
    assert!(directory::local_dir(Some("relative")).is_err());
}

#[test]
fn directories_and_zero_length_files_are_distinct_and_collisions_are_explicit() {
    let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
    directory::mkdir_local(&dir).unwrap();
    let file = dir.join("文件.txt");
    fs::write(&file, []).unwrap();
    fs::create_dir(dir.join("empty")).unwrap();
    let listing = directory::local(dir.to_str()).unwrap();
    assert!(
        listing
            .entries
            .iter()
            .any(|e| e.name == "文件.txt" && e.size == Some(0) && e.stamp.is_some())
    );
    assert!(
        listing
            .entries
            .iter()
            .any(|e| e.name == "empty" && e.kind == directory::Kind::Folder && e.stamp.is_none())
    );
    for entry in &listing.entries {
        let meta = directory::local_metadata(&dir.join(&entry.name)).unwrap();
        assert_eq!(*entry, directory::local_entry(entry.name.clone(), &meta));
    }
    assert_eq!(
        directory::absent(fs::symlink_metadata(&file)),
        Err(directory::COLLISION.into())
    );
    assert!(directory::absent(fs::symlink_metadata(dir.join("missing"))).is_ok());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stale_close_and_config_generation_cannot_affect_the_next_session() {
    let state = test_state();
    let path = std::env::temp_dir().join("config.json");
    *state.config_path.lock().unwrap() = path.clone();
    let manager = FileManager::default();
    let start = || Session::new(state.clone(), "a".into(), path.clone(), 1);
    let first = manager.begin(start(), None, None).unwrap();
    let old = manager.get(first).unwrap();
    let next = manager.begin(start(), None, None).unwrap();
    assert_ne!(first, next);
    manager.close(Some(first));
    assert!(old.current().is_err());
    assert!(manager.get(first).is_err());
    assert!(manager.get(next).is_ok());
    state.config_generation.store(2, Ordering::Release);
    assert!(manager.get(next).is_err());
    assert!(manager.begin(start(), None, None).is_err());
    assert!(state.approved_auto_start.lock().unwrap().is_none());
    assert!(state.pending_starts.lock().unwrap().is_empty());
}

#[test]
fn only_offline_rejection_before_a_new_transfer_is_resumable() {
    let state = test_state();
    let path = std::env::temp_dir().join("config.json");
    *state.config_path.lock().unwrap() = path.clone();
    let manager = FileManager::default();
    let session = Session::new(state, "b".into(), path, 1);
    let active = manager.begin(session, None, None).unwrap();

    // Neither the missing session nor the disconnected session can enter run().
    for id in [Uuid::new_v4(), active] {
        for checking in [false, true] {
            let request = serde_json::from_value(serde_json::json!({
                "id": Uuid::new_v4(),
                "upload": true,
                "localDir": std::env::temp_dir(),
                "remoteDir": "/",
                "name": "queue-test.txt",
                "kind": "file",
                "size": 0
            }))
            .unwrap();
            let proof = checking.then(|| ("existing".into(), None));
            let result =
                tauri::async_runtime::block_on(super::execute(&manager, id, request, proof));
            let error = result.err().expect("no SSH connection was opened");
            assert!(error.disconnected);
            assert_eq!(error.code, if checking { "failed" } else { "not_started" });
            assert!(error.receipt.is_none() && error.temporary.is_none());
            assert!(manager.get(active).unwrap().job.lock().unwrap().is_none());
        }
    }

    let denied = super::before_dispatch("未授权".into(), false, false);
    assert_eq!(denied.code, "failed");
    assert!(!denied.disconnected);
    let attempted = super::job::Failure::from("已进入传输").offline();
    assert_eq!(attempted.code, "failed");
}

#[test]
fn progress_and_cancellation_tokens_are_independent() {
    let first = Job::new(Uuid::new_v4());
    let second = Job::new(Uuid::new_v4());
    first.cancel();
    assert_ne!(first.id, second.id);
    let json = serde_json::to_value(second.progress().unwrap()).unwrap();
    assert_eq!(json["bytes"], 0);
    assert_eq!(json["scanning"], true);
    assert_eq!(json["id"], second.id.to_string());
}

#[test]
fn disconnected_and_uncertain_results_are_distinct_from_ordinary_failures() {
    let single = super::job::Failure::from(directory::COLLISION);
    assert!(!single.disconnected && single.receipt.is_none());
    let lost = super::job::Failure::uncertain("receipt".into());
    assert!(lost.disconnected);
    assert_eq!(lost.code, "uncertain");
    assert_eq!(lost.receipt.as_deref(), Some("receipt"));
    let source = super::job::Failure::from(super::job::CHANGED);
    assert_eq!(source.code, "changed");
    assert_eq!(
        super::job::Failure::from(super::job::CANCELLED).code,
        "cancelled"
    );
}

#[test]
fn failed_local_rename_keeps_proof_on_uncertain_outcomes_without_stopping_ssh() {
    use super::job::Failure;
    use std::io::{self, ErrorKind};

    for kind in [
        ErrorKind::TimedOut,
        ErrorKind::NotConnected,
        ErrorKind::ConnectionReset,
        ErrorKind::BrokenPipe,
        ErrorKind::Other,
        ErrorKind::NotFound,
    ] {
        let error = Failure::local_publish(io::Error::from(kind), "receipt".into());
        assert_eq!(error.code, "uncertain");
        assert_eq!(error.receipt.as_deref(), Some("receipt"));
        assert!(!error.disconnected);
        assert!(!error.message.contains("已保存"));
    }
    for kind in [
        ErrorKind::AlreadyExists,
        ErrorKind::PermissionDenied,
        ErrorKind::InvalidInput,
    ] {
        let error = Failure::local_publish(io::Error::from(kind), "receipt".into());
        assert_eq!(error.code, "failed");
        assert!(!error.disconnected && error.receipt.is_none());
        if kind == ErrorKind::AlreadyExists {
            assert_eq!(error.message, directory::COLLISION);
        }
    }
}

#[test]
fn read_verification_does_not_double_count_transfer_bytes() {
    let job = Job::new(Uuid::new_v4());
    job.scan(1, 128).unwrap();
    job.phase("copying").unwrap();
    job.advance(128).unwrap();
    job.finish_item().unwrap();
    job.phase("verifying").unwrap();
    let snapshot = serde_json::to_value(job.progress().unwrap()).unwrap();
    assert_eq!(snapshot["phase"], "verifying");
    assert_eq!(snapshot["bytes"], 128);
    assert_eq!(snapshot["finished"], 1);
    assert_eq!(snapshot["scanning"], false);
}

#[test]
fn cancellation_and_publishing_are_mutually_exclusive() {
    let cancelled = Job::new(Uuid::new_v4());
    assert!(cancelled.cancel());
    assert_eq!(
        cancelled.start_publish().unwrap_err(),
        super::job::CANCELLED
    );

    let publishing = Job::new(Uuid::new_v4());
    publishing.start_publish().unwrap();
    assert!(!publishing.cancel());
    publishing.phase("finalizing").unwrap();
    assert!(!publishing.cancel());
    let info = serde_json::to_value(publishing.progress().unwrap()).unwrap();
    assert_eq!(info["phase"], "finalizing");
    assert_eq!(info["scanning"], false);
}

#[test]
fn published_files_keep_proof_but_do_not_claim_a_disconnect_or_a_staging_file() {
    let error = super::job::Failure::saved("result-id".to_string(), "内容不一致".to_string());
    assert_eq!(error.code, "uncertain");
    assert_eq!(error.receipt.as_deref(), Some("result-id"));
    assert!(!error.disconnected);
    assert!(error.temporary.is_none());
    assert!(error.message.contains("已保存"));
    assert!(error.message.contains("内容不一致"));
}

#[test]
fn cleanup_of_a_specific_stage_is_independent_from_byte_counts() {
    let job = Job::new(Uuid::new_v4());
    job.advance(23).unwrap();
    assert!(
        serde_json::to_value(job.progress().unwrap())
            .unwrap()
            .get("temporary")
            .is_none()
    );
    job.unconfirmed_cleanup(".ssh-forward-test.part").unwrap();
    let result = serde_json::to_value(job.progress().unwrap()).unwrap();
    assert_eq!(result["temporary"], ".ssh-forward-test.part");
    assert_eq!(result["bytes"], 23);
}
