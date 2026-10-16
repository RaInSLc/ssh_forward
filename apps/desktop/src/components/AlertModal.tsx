import type { AlertKind } from "../types";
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
  networkError: {
    title: "网络异常",
    hint: "连接过程中出现网络错误。通常是本地或对端网络波动导致，程序会自动重试；若持续失败请检查网络连接。",
  },
};

export type AlertPayload = {
  tunnel: string;
  kind: AlertKind;
  message: string;
  paused: boolean;
};

export function AlertModal({ alert, close, diagnostics }: {
  alert: AlertPayload;
  close: () => void;
  diagnostics: () => void;
}) {
  const meta = ALERT_META[alert.kind];
  return <Modal title={`连接异常：${meta.title}`} close={close}>
    <p className="form-error" role="alert"><strong>{alert.tunnel}</strong><br />
      {alert.paused
        ? "自动重连已暂停，恢复后需手动重试。"
        : "程序将自动重试恢复连接。"}</p>
    <p className="field-hint">{meta.hint}</p>
    <pre className="alert-detail">{alert.message}</pre>
    <div className="form-actions">
      <button type="button" onClick={diagnostics}>查看诊断日志</button>
      <button type="button" className="primary" onClick={close}>关闭</button>
    </div>
  </Modal>;
}
