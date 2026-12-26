use std::time::Instant;

use super::RuntimeStore;
use crate::runtime_support::{ForwardControl, verify_local_listening};

#[derive(Debug)]
struct DummyForward(Vec<std::net::IpAddr>);

impl ForwardControl for DummyForward {
    fn running(&mut self) -> Result<bool, String> {
        Ok(true)
    }
    fn stop_forward(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn exit_stderr_tail(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn local_listening_ips(&self) -> Vec<std::net::IpAddr> {
        self.0.clone()
    }
    fn remote_forward_confirmed(&self) -> bool {
        false
    }
}

#[test]
fn detects_a_bound_listening_port_without_connecting() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let tunnel: ssh_forward_config::Tunnel = serde_json::from_value(serde_json::json!({
        "id": "id", "name": "t", "host_id": "h", "type": "local",
        "local": { "host": "127.0.0.1", "port": port },
        "remote": { "host": "127.0.0.1", "port": 80 }
    }))
    .unwrap();
    let matching = DummyForward(vec!["127.0.0.1".parse().unwrap()]);
    assert!(verify_local_listening(&matching, &tunnel).unwrap());
    let mismatched = DummyForward(vec!["::1".parse().unwrap()]);
    assert!(verify_local_listening(&mismatched, &tunnel).is_err());
}

#[test]
fn duplicate_start_while_running_does_not_accumulate_open_on_ready() {
    let mut store = RuntimeStore::<DummyForward>::new();
    let now = Instant::now();
    let t1 = store.begin_start("id", true, false).unwrap();
    assert!(
        !store
            .commit_start("id", &t1, DummyForward(vec![]), now)
            .unwrap()
    );
    // 运行中重复请求打开浏览器启动，必须被忽略且不得累积到下次重连。
    assert!(store.begin_start("id", true, true).is_none());
    let (gen_id, fwd) = store.take_forward("id").unwrap();
    let _ = store.finish_probe_with_warning(
        "id",
        gen_id,
        fwd,
        Ok(false),
        "dropped".into(),
        None,
        true,
        now,
    );
    let t2 = store.begin_start("id", false, false).unwrap();
    assert!(
        !store
            .commit_start("id", &t2, DummyForward(vec![]), now)
            .unwrap()
    );
}
