import type { AlertKind, Status } from "../types";
import type { AlertPayload } from "../tunnelAlerts";
import { Modal } from "./Modal";

const ALERT_META: Record<AlertKind, { title: string; hint: string }> = {
  remoteServiceDown: {
    title: "对端服务丢失",
    hint: "SSH 通道已建立，但远端目标服务不可达。请确认远端主机上对应端口的服务正在运行、监听地址允许本机访问，以及反向转发的远端端口是否被占用。",
  },
  sshUnreachable: {
    title: "SSH 无法连接",
    hint: "无法建立 SSH 连接。请检查网络是否可达、服务器地址与端口、用户名与密码/密钥是否正确、Host Key 是否变更，以及 SSH Agent 是否在运行。",
  },
  configuration: {
    title: "请核对连接授权",
    hint: "配置或自动连接权限发生了变化。可手动启动，或到全局网络与保活设置中勾选“预览并授权”，再点击“切换配置”。",
  },
  networkError: {
    title: "网络异常",
    hint: "连接过程中出现网络错误。通常是本地或对端网络波动导致，程序会自动重试；若持续失败请检查网络连接。",
  },
};

export function AlertModal({ alerts, statuses, close, diagnostics }: {
  alerts: AlertPayload[];
  statuses: Record<string, Status>;
  close: () => void;
  diagnostics: (tunnel: string) => void;
}) {
  const single = alerts.length === 1;
  const affected = new Set(alerts.map((alert) => alert.tunnel));
  const active = Object.entries(statuses).filter(([, status]) => status.state !== "stopped");
  const allAffected = active.length > 0 && active.every(([name]) => affected.has(name));
  const title = single ? ALERT_META[alerts[0].kind].title
    : allAffected ? "全部转发连接异常" : `${alerts.length} 个转发连接异常`;
  const paused = alerts.filter((alert) => alert.paused).length;
  return <Modal title={`连接异常：${title}`} close={close}>
    <p className="form-error" role="alert"><strong>{single ? alerts[0].tunnel
      : allAffected ? `全部 ${alerts.length} 个转发连接异常` : `${alerts.length} 个转发连接异常`}</strong><br />
      {single ? alerts[0].paused
        ? "自动重连已暂停，恢复后需手动重试。"
        : "程序将自动重试恢复连接。"
        : paused === alerts.length ? "全部转发自动重连已暂停，恢复后需手动重试。"
          : paused ? `${paused} 个转发自动重连已暂停，需手动重试；其余转发将自动重试恢复连接。`
          : "程序将自动重试恢复连接，本次异常已合并提示。"}</p>
    {single ? <>
      <p className="field-hint">{ALERT_META[alerts[0].kind].hint}</p>
      <pre className="alert-detail">{alerts[0].message}</pre>
    </> : <ul className="alert-list" aria-label="受影响的转发">
      {alerts.map((alert) => <li key={alert.tunnel}>
        <strong>{alert.tunnel}</strong>
        <p className="field-hint">{ALERT_META[alert.kind].title} · {alert.paused ? "重连已暂停，需手动重试" : "正在自动重试"}</p>
        <details><summary>查看错误详情</summary>
          <p className="field-hint">{ALERT_META[alert.kind].hint}</p>
          <pre className="alert-detail">{alert.message}</pre>
        </details>
        <div className="form-actions"><button type="button" onClick={() => diagnostics(alert.tunnel)}
          aria-label={`查看 ${alert.tunnel} 的诊断日志`}>查看诊断日志</button></div>
      </li>)}
    </ul>}
    <div className="form-actions">
      {single && <button type="button" onClick={() => diagnostics(alerts[0].tunnel)}>查看诊断日志</button>}
      <button type="button" className="primary" onClick={close}>{single ? "关闭" : "全部关闭"}</button>
    </div>
  </Modal>;
}
