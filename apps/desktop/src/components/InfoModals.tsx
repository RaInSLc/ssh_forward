import type { Update } from "@tauri-apps/plugin-updater";
import { repositoryUrl } from "../appDefaults";
import { Modal } from "./Modal";

export function DiagnosticsModal({ diagnostics, loading, copied, close, copy }: {
  diagnostics: { tunnel: string; text: string }; loading: boolean; copied: boolean;
  close: () => void; copy: () => void;
}) {
  return <Modal title={`诊断日志：${diagnostics.tunnel}`} close={close}>
    <p className="field-hint">下面是 OpenSSH 连接过程中的原始输出，用于定位认证、Host Key 与网络问题。</p>
    <textarea className="diagnostics-output" readOnly rows={16}
      value={loading ? "正在读取诊断信息..." : diagnostics.text} />
    <div className="form-actions"><button type="button" onClick={copy}
      disabled={loading || !diagnostics.text}>{copied ? "✓ 已复制" : "复制全部"}</button>
      <button type="button" className="primary" onClick={close}>关闭</button></div>
  </Modal>;
}

export function AboutModal({ version, update, checking, progress, downloaded, message,
  close, checkUpdate, install, restart }: {
  version: string; update: Update | null; checking: boolean; progress: number | null;
  downloaded: boolean; message: string; close: () => void; checkUpdate: () => Promise<void>;
  install: () => Promise<void>; restart: () => Promise<void>;
}) {
  return <Modal title="关于 SSH Forward" close={close}><div className="about">
    <p style={{ fontSize: "16px", fontWeight: "bold" }}>SSH Forward v{version}</p>
    <p>基于 OpenSSH 的本地端口转发、动态 SOCKS5 代理与反向转发客户端。</p>
    <a href={repositoryUrl} target="_blank" rel="noreferrer">{repositoryUrl}</a>
    <div className="update-box"><div className="update-status">{message || `当前已安装版本: v${version}`}</div>
      {progress !== null && <div className="update-progress-track"><div className="update-progress-fill"
        style={{ width: `${progress}%` }}></div></div>}
      {update?.body && <p style={{ fontSize: "12px", marginTop: "6px", whiteSpace: "pre-wrap" }}>
        <strong>更新说明：</strong><br />{update.body}</p>}
      <div className="update-actions">{downloaded ? <button type="button" className="update-btn"
        onClick={() => void restart()}>立即重启应用</button> :
        update ? <button type="button" className="update-btn"
          disabled={progress !== null} onClick={() => void install()}>
          {progress !== null ? `下载中 ${progress}%` : "立即更新并安装"}</button> :
          <button type="button" className="update-btn secondary" disabled={checking}
            onClick={() => void checkUpdate()}>{checking ? "正在检查..." : "检查更新"}</button>}
      </div>
    </div>
  </div></Modal>;
}
