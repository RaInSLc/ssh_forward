use super::*;

fn fixture() -> Config {
    serde_json::from_value(serde_json::json!({
        "version": 2,
        "hosts": [
            { "id":"cbfb9683-a82e-4b7d-a846-164b821e744f", "name":"A",
              "hostname":"a.example.test", "username":"one" },
            { "id":"5ad0fcf0-8e4b-4faf-a28a-a5e11bbe9107", "name":"B",
              "hostname":"b.example.test", "username":"two",
              "jump_host_id":"cbfb9683-a82e-4b7d-a846-164b821e744f" }
        ]
    }))
    .unwrap()
}

#[test]
fn resolves_by_id_only_and_never_drops_an_unavailable_jump() {
    let mut config = fixture();
    let id = config.hosts[1].id.clone();
    assert!(route(&config, "B").is_err());
    assert!(route(&config, &config.hosts[0].id).unwrap().1.is_none());
    let (target, jump) = route(&config, &id).unwrap();
    assert_eq!(target.username, "two");
    assert_eq!(jump.unwrap().username, "one");
    config.hosts[1].enabled = false;
    assert!(route(&config, &id).is_err());
    config.hosts[1].enabled = true;
    config.hosts[0].enabled = false;
    assert!(route(&config, &id).is_err());
    config.hosts.remove(0);
    assert!(route(&config, &id).is_err());
}

#[test]
fn console_flags_select_only_the_requested_client() {
    for (kind, label) in [(Client::Ssh, "SSH"), (Client::Sftp, "SFTP")] {
        assert_eq!(Client::from_flag(kind.flag().as_ref()), Some(kind));
        assert_eq!(kind.label(), label);
    }
    assert_eq!(
        Client::from_flag("--ssh-forward-internal-proxy".as_ref()),
        None
    );
    assert_eq!(
        Client::from_flag("--ssh-forward-internal-ssh-extra".as_ref()),
        None
    );
}

#[test]
fn stale_request_fails_before_starting_or_touching_host_keys() {
    for client in [Client::Ssh, Client::Sftp] {
        stale_request(client);
    }
}

fn stale_request(client: Client) {
    let dir = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&dir).unwrap();
    let path = dir.join("config.json");
    let prefs = dir.join("preferences.json");
    let config = fixture();
    let id = &config.hosts[1].id;
    ssh_forward_config::save(&path, &config).unwrap();
    let before = revision(&path, &prefs).unwrap();
    let terminal = console::Terminal::attach(client).unwrap();
    fs::write(&prefs, "{}").unwrap();
    assert_eq!(
        session(&path, &prefs, id, &before, &terminal),
        Err(CHANGED.into())
    );
    let newer = revision(&path, &prefs).unwrap();
    fs::write(&path, "{}").unwrap();
    assert_eq!(
        session(&path, &prefs, id, &newer, &terminal),
        Err(CHANGED.into())
    );
    assert!(!known_hosts_path(&path).exists());
    assert!(fs::read_dir(&dir).unwrap().all(|file| {
        !file
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".known_hosts-")
    }));
    fs::remove_dir_all(dir).unwrap();
}
