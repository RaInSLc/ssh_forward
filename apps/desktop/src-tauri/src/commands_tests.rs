use super::{check_ssh_key_tools, get_available_port, prepare_ssh_key};

#[test]
fn check_key_tools_async_command_detects_installed_openssh() {
    let status = tauri::async_runtime::block_on(check_ssh_key_tools())
        .unwrap_or_else(|error| panic!("OpenSSH tool detection failed: {error}"));
    assert!(status.ssh_version.contains("OpenSSH"));
    assert!(status.keygen_available);
}

#[test]
fn prepare_key_async_command_preserves_missing_file_error() {
    let missing = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/key-command-tests")
        .join(format!(
            "missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    let result =
        tauri::async_runtime::block_on(prepare_ssh_key(crate::key_provisioning::PrepareKeyInput {
            private_key_path: missing.display().to_string(),
            generate: false,
        }));
    assert!(matches!(result, Err(message) if message == "私钥文件不存在"));
    assert!(!missing.exists());
}

#[test]
fn available_port_supports_default_ipv4_and_hostname() {
    for host in [None, Some("127.0.0.1".into()), Some("localhost".into())] {
        assert_ne!(get_available_port(host).unwrap(), 0);
    }
}

#[test]
fn available_port_supports_ipv6_loopback() {
    assert_ne!(get_available_port(Some("::1".into())).unwrap(), 0);
    assert_ne!(get_available_port(Some("[::1]".into())).unwrap(), 0);
}

#[test]
fn available_port_rejects_non_local_bind_addresses() {
    assert!(get_available_port(Some("192.0.2.1".into())).is_err());
}
