use super::*;
use crate::files::tests::test_state;

struct Fixture {
    state: AppState,
    path: PathBuf,
    manager: FileManager,
}

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.json");
        let mut state = test_state();
        *state.config_path.lock().unwrap() = path.clone();
        state.preferences_path = dir.join("preferences.json");
        fs::write(&path, "{}").unwrap();
        fs::write(&state.preferences_path, "{}").unwrap();
        Self {
            state,
            path,
            manager: FileManager::default(),
        }
    }

    fn session(&self) -> Session {
        Session::new(self.state.clone(), "b".into(), self.path.clone(), 1)
    }

    fn start(&self, original: Option<Uuid>) -> Arc<Session> {
        let id = self
            .manager
            .begin(self.session(), original, Some(1))
            .unwrap();
        let active = self.manager.get(id).unwrap();
        // Bind the original revision without opening an SSH connection.
        if original.is_none() {
            let revision = active.read_revision().unwrap();
            active.selection.revision.set(revision).unwrap();
        }
        active
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.manager.close(None);
        fs::remove_dir_all(self.path.parent().unwrap()).unwrap();
    }
}

#[test]
fn transient_read_failure_ends_connection_but_retries_use_the_original_receipt_scope() {
    let fixture = Fixture::new();
    let first = fixture.start(None);
    let original = Some(first.id);
    let scope = first.scope().unwrap().finalize();
    fs::remove_file(&fixture.path).unwrap();
    assert!(first.verify().is_err());
    assert!(first.current().is_err());
    fixture.manager.close(original);
    let retry = fixture.start(original);
    assert!(matches!(retry.connect(), Err(ConnectError::Fatal(_))));
    assert!(retry.process.get().is_none());
    fixture.manager.close(Some(retry.id));

    fs::write(&fixture.path, "{}").unwrap();
    let resumed = fixture.start(original);
    assert_ne!(first.id, resumed.id);
    assert_eq!(scope, resumed.scope().unwrap().finalize());
    assert!(resumed.ready().is_err());
    fixture.manager.close(Some(resumed.id));
    let fresh = fixture.start(None);
    assert_ne!(scope, fresh.scope().unwrap().finalize());
    assert!(
        fixture
            .manager
            .begin(fixture.session(), original, None)
            .is_err()
    );
    assert!(fresh.current().is_ok());
}

#[test]
fn different_bytes_or_preferences_revoke_the_old_page_even_after_restoration() {
    for preferences in [false, true] {
        let fixture = Fixture::new();
        let first = fixture.start(None);
        let original = Some(first.id);
        fixture.manager.close(original);
        let file = if preferences {
            &fixture.state.preferences_path
        } else {
            &fixture.path
        };
        // Same parsed JSON, different raw bytes. Generation and visible route are unchanged.
        fs::write(file, "{ }").unwrap();
        let stale = fixture.start(original);
        assert!(matches!(
            stale.connect(),
            Err(ConnectError::Stale { stale: true })
        ));
        assert!(stale.process.get().is_none());
        assert!(!known_hosts_path(&fixture.path).exists());
        fixture.manager.close(Some(stale.id));
        fs::write(file, "{}").unwrap();
        assert!(
            fixture
                .manager
                .begin(fixture.session(), original, None)
                .is_err()
        );
        assert!(fixture.start(None).verify().is_ok());
    }
}

#[test]
fn mismatched_original_session_and_selectors_cannot_replace_a_live_session() {
    let fixture = Fixture::new();
    let first = fixture.start(None);
    let original = Some(first.id);
    let create = |id: &str, path: PathBuf, generation| {
        Session::new(fixture.state.clone(), id.into(), path, generation)
    };
    for candidate in [
        create("a", fixture.path.clone(), 1),
        create("b", fixture.path.with_file_name("other.json"), 1),
        create("b", fixture.path.clone(), 2),
    ] {
        assert!(fixture.manager.begin(candidate, original, None).is_err());
    }
    assert!(
        fixture
            .manager
            .begin(fixture.session(), original, Some(2))
            .is_err()
    );
    assert!(fixture.manager.get(first.id).is_ok());
    fixture.state.auto_start_epoch.store(2, Ordering::Release);
    assert!(first.verify().is_err());
    assert!(
        fixture
            .manager
            .begin(fixture.session(), original, None)
            .is_err()
    );
    let new_id = fixture
        .manager
        .begin(fixture.session(), None, Some(2))
        .unwrap();
    assert!(fixture.manager.get(new_id).is_ok());
}
