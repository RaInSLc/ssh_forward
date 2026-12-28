import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type StartupStatus = {
  eligible: number;
  approved: string[];
  stored: number;
};

type Props = {
  epoch?: number;
  generation?: number;
  disabled: boolean;
  resetChoice: () => void;
};

export function StartupAuthorization({ epoch, generation, disabled, resetChoice }: Props) {
  const [status, setStatus] = useState<StartupStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const revision = useRef(0);
  useEffect(() => {
    const request = ++revision.current;
    setStatus(null);
    setBusy(false);
    setMessage("");
    if (epoch == null || generation == null) return;
    void invoke<StartupStatus>("get_startup_authorization", { epoch, generation })
      .then((result) => {
        if (revision.current === request && Array.isArray(result?.approved)) setStatus(result);
      })
      .catch((error) => {
        if (revision.current === request) setMessage(`自启授权暂不可读 · ${String(error)}`);
      });
    return () => { revision.current++; };
  }, [epoch, generation]);

  const revoke = async () => {
    if (!status || busy || disabled || !window.confirm([
      "撤销当前配置的全部自启授权？",
      "将取消尚未完成的首次自动连接，保留已建立的转发及其断线重连设置。",
      "转发配置和应用开机启动设置均保持不变。",
    ].join("\n"))) return;
    const current = revision.current;
    setBusy(true);
    try {
      await invoke("revoke_startup_authorization", { epoch, generation });
      if (current !== revision.current) return;
      resetChoice();
      setStatus({ ...status, approved: [], stored: 0 });
      setMessage("自启授权已撤销，已建立的连接可继续使用。");
    } catch (error) {
      if (current === revision.current) setMessage(`撤销失败 · ${String(error)}`);
    } finally {
      if (current === revision.current) setBusy(false);
    }
  };

  if (!status && !message) return null;
  return <div className="startup-authorization">
    {status && <>
      <small className="field-hint" title={status.approved.join("\n")}>
        当前配置 · 下次启动已授权 {status.approved.length} / {status.eligible} 条
      </small>
      {status.stored > 0 && <button type="button" className="btn-sm" disabled={disabled || busy}
        onClick={() => void revoke()}>{busy ? "正在撤销…" : "撤销自启授权"}</button>}
      {status.approved.length > 0 && <details>
        <summary>查看已授权转发</summary>
        <ul>{status.approved.map((name) => <li key={name}>{name}</li>)}</ul>
      </details>}
    </>}
    {message && <small className="field-hint" role="status">{message}</small>}
  </div>;
}
