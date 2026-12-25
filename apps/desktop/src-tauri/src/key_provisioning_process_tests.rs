use super::*;
use ssh_forward_config::{Auth, Config, Host};

#[test]
fn prepare_connection_builds_a_proxy_and_brackets_ipv6_login() {
    let mut config = Config::default();
    let jump = Host {
        id: "jump".into(),
        name: "jump".into(),
        hostname: "[2001:db8::1]".into(),
        port: 2200,
        username: "jump-user".into(),
        auth: Auth::default(),
        jump_host_id: None,
        proxy_command: None,
        identities_only: None,
        certificate_file: None,
        compression: None,
        custom_options: Vec::new(),
        enabled: true,
    };
    let host = Host {
        id: "host".into(),
        name: "host".into(),
        hostname: "2001:db8::2".into(),
        port: 22,
        username: "user".into(),
        auth: Auth::default(),
        jump_host_id: Some(jump.id.clone()),
        proxy_command: None,
        identities_only: None,
        certificate_file: None,
        compression: None,
        custom_options: Vec::new(),
        enabled: true,
    };
    config.hosts = vec![jump, host.clone()];

    let command = prepare_connection(&config, &host, None, None).unwrap();
    let args: Vec<_> = command
        .get_args()
        .map(|arg| arg.to_str().unwrap())
        .collect();

    assert!(args.iter().any(|arg| arg.starts_with("ProxyCommand=")));
    assert_eq!(args.last().copied(), Some("user@[2001:db8::2]"));
}

fn child(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "key_provisioning_process::tests::tool_child",
        "--nocapture",
    ]);
    command.env("SSH_FORWARD_TOOL_TEST_MODE", mode);
    command
}

#[test]
fn tool_child() {
    match std::env::var("SSH_FORWARD_TOOL_TEST_MODE").as_deref() {
        Ok("sleep") => thread::sleep(Duration::from_secs(60)),
        Ok("job-parent") => {
            // Spawn immediately: containment must already be active at process entry.
            let mut descendant = child("job-descendant").spawn().unwrap();
            descendant.wait().unwrap();
        }
        Ok("job-descendant") => {
            thread::sleep(Duration::from_secs(2));
            std::fs::write(
                std::env::var_os("SSH_FORWARD_JOB_MARKER").unwrap(),
                b"survived",
            )
            .unwrap();
        }
        Ok("inherited-pipes") => {
            let descendant = child("hold-pipes")
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            // Intentionally orphan this short-lived child to reproduce inherited handles.
            std::mem::forget(descendant);
            std::process::exit(0);
        }
        Ok("hold-pipes") => {
            // 占住继承管道的时长必须远大于「Deadline + 全量并行测试下的进程启动延迟」，
            // 否则 4s 左右无法区分「Deadline 被管道延长」与「并行负载导致的进程启动变慢」。
            thread::sleep(Duration::from_secs(15));
            std::process::exit(0);
        }
        Ok("output") => {
            std::io::stdout()
                .write_all(&vec![b'x'; 256 * 1024])
                .unwrap();
            std::io::stderr()
                .write_all(&vec![b'y'; 256 * 1024])
                .unwrap();
        }
        Ok("askpass") => {
            assert_eq!(std::env::var("SSH_ASKPASS_REQUIRE").unwrap(), "force");
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).unwrap();
            assert_eq!(input, b"public-key-test-input\n");
        }
        Ok("oversized-stdout") => {
            std::io::stdout()
                .write_all(&vec![b'x'; OUTPUT_LIMIT * 3])
                .unwrap();
            std::io::stderr().write_all(b"drained").unwrap();
        }
        Ok("oversized-stderr") => {
            std::io::stderr()
                .write_all(&vec![b'y'; OUTPUT_LIMIT * 3])
                .unwrap();
            std::io::stdout().write_all(b"drained").unwrap();
        }
        _ => {}
    }
}

#[cfg(windows)]
#[test]
fn windows_timeout_job_terminates_descendant_before_delayed_write() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/job-cleanup-tests");
    std::fs::create_dir_all(&directory).unwrap();
    let marker = directory.join(format!(
        "{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut command = child("job-parent");
    command.env("SSH_FORWARD_JOB_MARKER", &marker);
    let result = command_output_with_timeout(&mut command, Duration::from_millis(700));
    thread::sleep(Duration::from_secs(3));
    let survived = marker.exists();
    if survived {
        std::fs::remove_file(&marker).unwrap();
    }
    assert!(result.unwrap_err().contains("超时"));
    assert!(!survived, "descendant survived job cleanup");
}

#[test]
fn inherited_pipes_do_not_extend_local_or_ssh_deadlines() {
    for ssh in [false, true] {
        let start = Instant::now();
        let result = if ssh {
            ssh_output(
                &mut child("inherited-pipes"),
                None,
                Duration::from_millis(500),
            )
        } else {
            command_output_with_timeout(&mut child("inherited-pipes"), Duration::from_millis(500))
        };
        let elapsed = start.elapsed();
        // Allow the deliberately orphaned fixture to close inherited pipes before asserting.
        thread::sleep(Duration::from_secs(5));
        assert!(result.unwrap_err().contains("超时"));
        // 上限须远低于 hold-pipes 的 15s 占住时长，同时容忍全量并行测试下
        // 数秒级的进程启动/终止延迟（本机曾实测 elapsed 达 4.4s 导致偶发失败）。
        assert!(elapsed < Duration::from_secs(7), "elapsed: {elapsed:?}");
    }
}

#[test]
fn output_limit_accepts_exact_boundary_and_drains_overflow() {
    let bytes = vec![b'x'; OUTPUT_LIMIT];
    assert_eq!(collect_output(&mut bytes.as_slice()).unwrap(), bytes);
    let bytes = vec![b'y'; OUTPUT_LIMIT + 1];
    let mut pipe = bytes.as_slice();
    let error = collect_output(&mut pipe).unwrap_err();
    assert!(error.to_string().contains("输出超过"));
    assert!(pipe.is_empty());
}

#[test]
fn oversized_child_output_is_rejected_for_local_and_ssh_execution() {
    for mode in ["oversized-stdout", "oversized-stderr"] {
        let error =
            command_output_with_timeout(&mut child(mode), Duration::from_secs(10)).unwrap_err();
        assert!(error.contains("输出超过"), "{error}");
        let error = ssh_output(&mut child(mode), None, Duration::from_secs(10)).unwrap_err();
        assert!(error.contains("输出超过"), "{error}");
    }
}

#[test]
fn ssh_execution_preserves_askpass_and_delivers_stdin_eof() {
    let mut command = child("askpass");
    command.env("SSH_ASKPASS_REQUIRE", "force");
    let output = ssh_output(
        &mut command,
        Some(b"public-key-test-input\n"),
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(output.status.success(), "{:?}", output);
}

#[test]
fn ssh_execution_times_out_with_blocked_input_and_drains_large_output() {
    let start = Instant::now();
    let error = ssh_output(
        &mut child("sleep"),
        Some(&vec![b'z'; 1024 * 1024]),
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert!(error.contains("OpenSSH 操作超时"), "{error}");
    assert!(start.elapsed() < Duration::from_secs(10));
    let output = ssh_output(&mut child("output"), None, Duration::from_secs(10)).unwrap();
    assert!(output.status.success());
    assert_eq!(
        output.stdout.iter().filter(|byte| **byte == b'x').count(),
        256 * 1024
    );
    assert_eq!(output.stderr, vec![b'y'; 256 * 1024]);
}

#[test]
fn local_tool_timeout_terminates_sleeping_child() {
    let start = Instant::now();
    let error =
        command_output_with_timeout(&mut child("sleep"), Duration::from_millis(300)).unwrap_err();
    assert!(error.contains("超时"), "{error}");
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn local_tool_timeout_also_covers_blocked_stdin_writer() {
    let start = Instant::now();
    let error = command_output_with_input(
        &mut child("sleep"),
        Some(vec![b'z'; 1024 * 1024]),
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert!(error.contains("超时"), "{error}");
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn local_tool_drains_both_pipes_without_truncating_output() {
    let output =
        command_output_with_timeout(&mut child("output"), Duration::from_secs(10)).unwrap();
    assert!(output.status.success());
    assert_eq!(
        output.stdout.iter().filter(|byte| **byte == b'x').count(),
        256 * 1024
    );
    assert_eq!(output.stderr, vec![b'y'; 256 * 1024]);
}
