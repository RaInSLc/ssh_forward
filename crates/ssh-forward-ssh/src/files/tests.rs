use super::{
    Client, MAX_ENTRIES, publish_download,
    wire::{self, Reply, Request},
};
use std::{fs, io::ErrorKind, path::Path};

fn decoded(req: Request) -> Reply {
    let encoded = req.frame(88);
    let packet = wire::packet(&mut encoded.as_slice()).unwrap();
    let (id, reply) = Reply::decode(packet).unwrap();
    assert_eq!(id, 88);
    reply
}

#[test]
fn rejects_bad_lengths_before_allocating_or_reading_beyond_a_frame() {
    for size in [0, 4, wire::MAX_PACKET as u32 + 1, u32::MAX] {
        assert_eq!(
            wire::packet(&mut size.to_be_bytes().as_slice())
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
    }
    let mut reply = decoded(Request::new(104).int(500));
    assert!(reply.bytes(wire::MAX_NAME).is_err());
    let mut reply = decoded(Request::new(104).string([0xff, 2]));
    assert!(reply.name().is_err());
    let mut reply = decoded(Request::new(104).string(b"a\0b"));
    assert!(reply.name().is_err());
    let mut reply = decoded(Request::new(105).int(0x8000_0000).int(u32::MAX));
    assert!(reply.attrs().is_err());
    let mut reply = decoded(Request::new(105).int(0x10));
    assert!(reply.attrs().is_err());
}

#[test]
fn parses_large_offsets_unicode_and_optional_fields_without_losing_alignment() {
    let length = 7u64 * 1024 * 1024 * 1024 + 123;
    let mut response = decoded(
        Request::new(104)
            .string("中文 # [1].bin")
            .int(0x8000_000f)
            .offset(length)
            .int(5)
            .int(7)
            .int(0o100644)
            .int(1)
            .int(2)
            .int(1)
            .string("note")
            .string([0, 0xff])
            .int(77),
    );
    assert_eq!(response.name().unwrap(), "中文 # [1].bin");
    let attrs = response.attrs().unwrap();
    assert_eq!(attrs.size, Some(length));
    assert_eq!(attrs.mode, Some(0o100644));
    assert_eq!(attrs.mtime, Some(2));
    assert_eq!(response.int().unwrap(), 77);
}

#[test]
fn status_codes_do_not_leak_arbitrary_server_text_or_hide_end_of_directory() {
    for (code, expected) in [
        (1, ErrorKind::UnexpectedEof),
        (2, ErrorKind::NotFound),
        (3, ErrorKind::PermissionDenied),
        (8, ErrorKind::Unsupported),
    ] {
        let mut reply = decoded(
            Request::new(101)
                .int(code)
                .string("untrusted detail")
                .string(""),
        );
        let error = reply.expect(104).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert!(!error.to_string().contains("untrusted detail"));
    }
    assert!(decoded(Request::new(101).int(0)).expect(103).is_err());
}

#[test]
fn only_transport_status_codes_signal_disconnection() {
    for code in 0..=8 {
        let reply = decoded(Request::new(101).int(code));
        assert_eq!(reply.disconnected(), matches!(code, 6 | 7));
    }
    assert!(!decoded(Request::new(104).int(6)).disconnected());
}

#[test]
fn publish_never_overwrites_an_existing_file_or_directory() {
    let dir = std::env::temp_dir().join(format!("sftp-publish-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let staged = dir.join(".part");
    let existing = dir.join("existing");
    fs::write(&staged, b"new").unwrap();
    fs::write(&existing, b"keep").unwrap();
    assert!(publish_download(&staged, &existing).is_err());
    assert_eq!(fs::read(&existing).unwrap(), b"keep");
    publish_download(&staged, &dir.join("new")).unwrap();
    fs::create_dir(&staged).unwrap();
    fs::create_dir(dir.join("folder")).unwrap();
    assert!(publish_download(&staged, &dir.join("folder")).is_err());
    assert!(staged.is_dir());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn subsystem_has_no_pty_terminal_shell_or_tunnel_arguments() {
    let settings = ssh_forward_config::Settings::default();
    let host = serde_json::from_value(serde_json::json!({
        "id":"a", "name":"server", "hostname":"server.test", "port":2222, "username":"files"
    }))
    .unwrap();
    let spec = crate::ConnectionSpec {
        settings: &settings,
        host: &host,
        jump_host: None,
        known_hosts: Some(Path::new("known_hosts")),
    };
    let command = spec.prepare_sftp_subsystem().unwrap();
    let args: Vec<_> = command.get_args().map(|v| v.to_str().unwrap()).collect();
    assert_eq!(command.get_program(), "ssh");
    assert_eq!(
        &args[args.len() - 5..],
        &["-p", "2222", "--", "files@server.test", "sftp"]
    );
    for value in [
        "-T",
        "-s",
        "BatchMode=yes",
        "ControlPath=none",
        "ClearAllForwardings=yes",
    ] {
        assert!(args.contains(&value), "{value}");
    }
    for value in ["-N", "-L", "-D", "-R", "-P", "-t"] {
        assert!(!args.contains(&value), "{value}");
    }
}

#[test]
fn end_probe_requires_explicit_sftp_eof() {
    decoded(Request::new(101).int(1).string("EOF").string(""))
        .verify_eof()
        .unwrap();
    for (code, kind) in [
        (0, ErrorKind::InvalidData),
        (3, ErrorKind::PermissionDenied),
        (6, ErrorKind::NotConnected),
        (7, ErrorKind::NotConnected),
    ] {
        let error = decoded(Request::new(101).int(code))
            .verify_eof()
            .unwrap_err();
        assert_eq!(error.kind(), kind);
    }
    let error = decoded(Request::new(103).string([42]))
        .verify_eof()
        .unwrap_err();
    assert!(error.to_string().contains("不一致"));
    for reply in [
        Request::new(101),
        Request::new(103).string([]),
        Request::new(103).string([1, 2]),
        Request::new(104).int(1),
    ] {
        assert_eq!(
            decoded(reply).verify_eof().unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
}

#[test]
fn listing_limit_counts_real_names_with_or_without_dot_entries() {
    for dots in [false, true] {
        for count in [MAX_ENTRIES, MAX_ENTRIES + 1] {
            let mut page = Request::new(104).int(count as u32 + if dots { 2 } else { 0 });
            if dots {
                for name in [".", ".."] {
                    page = page.string(name).string("").int(0);
                }
            }
            for i in 0..count {
                page = page.string(i.to_string()).string("").int(0);
            }
            let mut replies = [decoded(page), decoded(Request::new(101).int(1))].into_iter();
            let result = Client::collect_entries(|| Ok(replies.next().unwrap()));
            if count == MAX_ENTRIES {
                assert_eq!(result.unwrap().len(), MAX_ENTRIES);
            } else {
                assert!(result.unwrap_err().to_string().contains("20,000"));
            }
        }
    }
}

#[test]
fn a_closed_stream_is_not_an_end_of_directory_reply() {
    let error = Client::collect_entries(|| Err(ErrorKind::UnexpectedEof.into())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
}
