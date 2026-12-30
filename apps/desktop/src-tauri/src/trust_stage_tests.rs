use super::*;

fn setup(policy: HostKeyPolicy) -> (PathBuf, PathBuf, KnownHostsStage) {
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&dir).unwrap();
    let hosts = dir.join("known_hosts");
    fs::write(&hosts, b"existing type one\n").unwrap();
    let stage = KnownHostsStage::prepare(&hosts, policy).unwrap();
    (dir, hosts, stage)
}

#[test]
fn replaced_stage_cannot_publish_or_delete_even_identical_bytes() {
    for policy in [HostKeyPolicy::AcceptNew, HostKeyPolicy::Strict] {
        for replacement in [
            b"existing type one\n".as_slice(),
            b"existing type one\nnew type two\n",
        ] {
            let (dir, hosts, stage) = setup(policy);
            let name = stage.path().to_owned();
            let moved = dir.join("moved");
            fs::rename(&name, &moved).unwrap();
            fs::write(&name, replacement).unwrap();
            assert!(stage.commit().is_err());
            drop(stage);
            assert_eq!(fs::read(&name).unwrap(), replacement);
            assert_eq!(fs::read(&moved).unwrap(), b"existing type one\n");
            assert_eq!(fs::read(&hosts).unwrap(), b"existing type one\n");
            fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn cleanup_revalidates_the_path_after_commit_or_cancellation() {
    for commit in [true, false] {
        let (dir, hosts, stage) = setup(HostKeyPolicy::AcceptNew);
        let name = stage.path().to_owned();
        let moved = dir.join("moved");
        fs::OpenOptions::new()
            .append(true)
            .open(&name)
            .unwrap()
            .write_all(b"new type two\n")
            .unwrap();
        let expected = fs::read(&name).unwrap();
        if commit {
            assert_eq!(stage.commit().unwrap(), expected);
        }
        fs::rename(&name, &moved).unwrap();
        fs::write(&name, b"unrelated").unwrap();
        drop(stage);
        assert_eq!(fs::read(&name).unwrap(), b"unrelated");
        assert_eq!(fs::read(&moved).unwrap(), expected);
        if commit {
            assert_eq!(fs::read(&hosts).unwrap(), expected);
        } else {
            assert_eq!(fs::read(&hosts).unwrap(), b"existing type one\n");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn missing_stage_cannot_commit_or_remove_the_moved_file() {
    let (dir, hosts, stage) = setup(HostKeyPolicy::AcceptNew);
    let moved = dir.join("moved");
    fs::rename(stage.path(), &moved).unwrap();
    assert!(stage.commit().is_err());
    drop(stage);
    assert_eq!(fs::read(&moved).unwrap(), fs::read(&hosts).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hard_link_prevents_publication_and_cleanup() {
    let (dir, hosts, stage) = setup(HostKeyPolicy::AcceptNew);
    let name = stage.path().to_owned();
    let other = dir.join("other");
    if let Err(error) = fs::hard_link(&name, &other) {
        // Hard links are unavailable on some network filesystems.
        assert!(matches!(
            error.kind(),
            io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied
        ));
        drop(stage);
        fs::remove_dir_all(dir).unwrap();
        return;
    }
    assert!(stage.commit().is_err());
    drop(stage);
    assert_eq!(fs::read(&name).unwrap(), fs::read(&hosts).unwrap());
    assert_eq!(fs::read(&other).unwrap(), fs::read(&hosts).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn busy_stage_is_neither_committed_nor_deleted() {
    let (dir, hosts, stage) = setup(HostKeyPolicy::AcceptNew);
    let name = stage.path().to_owned();
    let busy = fs::OpenOptions::new().append(true).open(&name).unwrap();
    assert!(stage.commit().is_err());
    drop(stage);
    drop(busy);
    assert_eq!(fs::read(&name).unwrap(), fs::read(&hosts).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn verified_reader_blocks_rename_and_edits_during_commit() {
    let (dir, _hosts, stage) = setup(HostKeyPolicy::Strict);
    let name = stage.path().to_owned();
    let (reader, _) = stage.owner.read(&name).unwrap();
    assert!(fs::rename(&name, dir.join("moved")).is_err());
    assert!(fs::write(&name, b"edited").is_err());
    drop(reader);
    stage.commit().unwrap();
    drop(stage);
    assert!(!name.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn symlink_back_to_original_is_not_a_valid_stage() {
    let (dir, hosts, stage) = setup(HostKeyPolicy::AcceptNew);
    let name = stage.path().to_owned();
    let moved = dir.join("moved");
    fs::rename(&name, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &name).unwrap();
    assert!(stage.commit().is_err());
    drop(stage);
    assert!(name.is_symlink());
    assert_eq!(fs::read(&moved).unwrap(), fs::read(&hosts).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn authorized_append_updates_trust_and_removes_only_the_stage() {
    let (dir, hosts, stage) = setup(HostKeyPolicy::AcceptNew);
    let name = stage.path().to_owned();
    fs::OpenOptions::new()
        .append(true)
        .open(&name)
        .unwrap()
        .write_all(b"new type two\n")
        .unwrap();
    let expected = b"existing type one\nnew type two\n";
    assert_eq!(stage.commit().unwrap(), expected);
    drop(stage);
    assert_eq!(fs::read(&hosts).unwrap(), expected);
    assert!(!name.exists());
    #[cfg(unix)]
    assert!(!name.parent().unwrap().exists());
    fs::remove_dir_all(dir).unwrap();
}
