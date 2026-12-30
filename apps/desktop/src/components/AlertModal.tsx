import type { AlertKind, Status } from "../types";
import type { AlertPayload } from "../tunnelAlerts";
import { Modal } from "./Modal";

const ALERT_META: Record<AlertKind, { title: string; hint: string }> = {
  forwardingDenied: {
    title: "转发请求被拒绝",
    hint: "请核对 SSH 账号允许的转发方向和目标地址。经跳板连接时，还需核对跳板到目标机的转发权限。",
  },
  remoteBindFailed: {
    title: "远端绑定未成功",
    hint: "未能确认反向转发在 SSH 服务器上的监听。请检查远端端口占用、绑定地址和服务端的监听策略。",
  },
  localBindFailed: {
    title: "本地监听未成功",
    hint: "请检查本机端口是否已被占用、监听地址是否可用，以及当前用户是否有权限绑定此端口。",
  },
  remoteServiceDown: {
    title: "转发目标连接失败",
    hint: "本次连接未到达目标。请核对连接发起端能否访问目标地址和端口。反向转发由本机连接服务。",
  },
  channelOpenFailed: {
    title: "转发通道打开失败",
    hint: "现有信息不足以定位原因。请查看这条转发的诊断日志，核对失败时间和链路。",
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
    hint: "连接异常，暂时无法确认原因。请检查网络状态并查看诊断日志。",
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
