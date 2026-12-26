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

#[test]
fn active_instances_exposes_removed_entries_and_cancel_instance_checks_generation() {
    let mut store = RuntimeStore::<DummyForward>::new();
    let now = Instant::now();
    let t1 = store.begin_start("removed-id", false, false).unwrap();
    let mut config = ssh_forward_config::Config::default();
    let tunnel: ssh_forward_config::Tunnel = serde_json::from_value(serde_json::json!({
        "id": "removed-id",
        "name": "legacy-web",
        "host_id": "h1",
        "type": "local",
        "local": { "host": "127.0.0.1", "port": 18080 },
        "remote": { "host": "127.0.0.1", "port": 80 }
    }))
    .unwrap();
    let host: ssh_forward_config::Host = serde_json::from_value(serde_json::json!({
        "id": "h1",
        "name": "jump-box",
        "hostname": "10.0.0.1",
        "port": 22,
        "username": "ops"
    }))
    .unwrap();
    config.hosts.push(host);
    config.tunnels.push(tunnel.clone());
    let meta = crate::runtime::ActiveTunnelMeta::from_tunnel_in_config(&tunnel, &config);
    store.set_meta("removed-id", meta);
    store
        .commit_start("removed-id", &t1, DummyForward(vec![]), now)
        .unwrap();

    // 从配置中删除该隧道后，active_instances 仍必须暴露该运行实例及 instance_id。
    config.tunnels.clear();
    let instances = store.active_instances(&config);
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].tunnel_id, "removed-id");
    assert_eq!(instances[0].instance_id, t1.generation);
    assert!(instances[0].removed_from_config);

    // 传入旧的或错误的 instance_id 必须被拒绝，传入匹配 instance_id 才允许停止。
    assert!(
        store
            .cancel_instance("removed-id", Some(t1.generation + 1))
            .is_err()
    );
    assert!(
        store
            .cancel_instance("removed-id", Some(t1.generation))
            .is_ok()
    );
}

#[test]
fn full_hop_route_summary_detects_upstream_host_port_or_jump_change() {
    let mut config = ssh_forward_config::Config::default();
    let target_host: ssh_forward_config::Host = serde_json::from_value(serde_json::json!({
        "id": "h-target",
        "name": "target",
        "hostname": "10.0.0.10",
        "port": 22,
        "username": "root",
        "jump_host_id": "h-jump"
    }))
    .unwrap();
    let jump_host: ssh_forward_config::Host = serde_json::from_value(serde_json::json!({
        "id": "h-jump",
        "name": "bastion",
        "hostname": "10.0.0.1",
        "port": 2222,
        "username": "jump"
    }))
    .unwrap();
    let tunnel: ssh_forward_config::Tunnel = serde_json::from_value(serde_json::json!({
        "id": "t1",
        "name": "db",
        "host_id": "h-target",
        "type": "local",
        "local": { "host": "127.0.0.1", "port": 15432 },
        "remote": { "host": "127.0.0.1", "port": 5432 }
    }))
    .unwrap();
    config.hosts.push(target_host);
    config.hosts.push(jump_host);
    config.tunnels.push(tunnel.clone());

    let meta = crate::runtime::ActiveTunnelMeta::from_tunnel_in_config(&tunnel, &config);
    assert!(meta.same_route_in_config(&tunnel, &config));

    // 修改跳板机端口后，即便目标主机与隧道本身未改，也必须判定路由漂移。
    config.hosts[1].port = 2223;
    assert!(!meta.same_route_in_config(&tunnel, &config));
}
