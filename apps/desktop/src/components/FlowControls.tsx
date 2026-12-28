import type { Flow } from "../connectionMetrics";

export function FlowControls({ flow, change }: { flow: Flow; change: (next: Flow) => void }) {
  return <div className="ov-tabs" role="group" aria-label="流量口径">
    <button aria-pressed={flow === "ssh"} onClick={() => change("ssh")}>SSH 传输</button>
    <button aria-pressed={flow === "service"} onClick={() => change("service")}>业务 TCP</button>
  </div>;
}

export function direction(ssh: boolean) {
  return ssh ? ["SSH 发送", "SSH 接收"] : ["发往服务", "来自服务"];
}
