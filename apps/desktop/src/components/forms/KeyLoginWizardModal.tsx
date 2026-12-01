import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Host, KeyDeployResult, KeyInfo, KeyToolStatus } from "../../types";
import { Field, Modal } from "../Modal";

export function KeyLoginWizardModal({ host, close, completed }: {
  host: Host; close: () => void; completed: () => Promise<void>;
}) {
  const [step, setStep] = useState(1);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const [generate, setGenerate] = useState(false);
  const [privateKeyPath, setPrivateKeyPath] = useState(host.auth.private_key ?? "");
  const [removePassword, setRemovePassword] = useState(false);
  const [tools, setTools] = useState<KeyToolStatus | null>(null);
  const [key, setKey] = useState<KeyInfo | null>(null);
  const [deployment, setDeployment] = useState<KeyDeployResult | null>(null);
  const requestId = useRef(0);
  const running = useRef(false);

  const run = async (operation: () => Promise<void>) => {
    if (running.current) return;
    running.current = true;
    const current = ++requestId.current; setBusy(true); setError("");
    try { await operation(); }
    catch (failure) { if (current === requestId.current) setError(String(failure)); }
    finally { running.current = false; if (current === requestId.current) setBusy(false); }
  };
  const dismiss = () => {
    if (running.current) { setStatus("操作正在进行，请等待完成后关闭。"); return; }
    requestId.current += 1; close();
  };
  const checkTools = () => run(async () => {
    const result = await invoke<KeyToolStatus>("check_ssh_key_tools");
    setTools(result); setStatus("OpenSSH 工具检查通过"); setStep(2);
  });
  const prepare = () => run(async () => {
    const result = await invoke<KeyInfo>("prepare_ssh_key", {
      input: { privateKeyPath, generate },
    });
    setKey(result); setPrivateKeyPath(result.privateKeyPath);
    setStatus(generate ? "Ed25519 密钥已生成" : "现有私钥检查通过"); setStep(3);
  });
  const deploy = () => run(async () => {
    const result = await invoke<KeyDeployResult>("deploy_host_public_key", {
      hostId: host.id, privateKeyPath,
    });
    setDeployment(result); setStatus(result.disposition === "inserted" ? "公钥已部署" : "远端已存在该公钥");
    setStep(4);
  });
  const verify = () => run(async () => {
    const result = await invoke<KeyInfo>("verify_host_private_key", {
      hostId: host.id, privateKeyPath,
    });
    setKey(result); setStatus("独立私钥登录验证成功"); setStep(5);
  });
  const commit = () => run(async () => {
    if (!removePassword && host.auth.type === "password") {
      setStatus("公钥已部署并验证；已保留密码认证，未修改本地认证方式");
      await completed(); close(); return;
    }
    await invoke<KeyInfo>("commit_host_private_key", {
      hostId: host.id, privateKeyPath, removeStoredPassword: removePassword,
    });
    setStatus("服务器认证方式已切换为私钥"); await completed(); close();
  });

  return <Modal title="配置 SSH 密钥登录" close={dismiss}>
    <div className="wizard-steps" aria-label="配置步骤">{[1, 2, 3, 4, 5].map((item) =>
      <span key={item} aria-current={step === item ? "step" : undefined}>{item}</span>)}</div>
    <section aria-busy={busy}>
      {step === 1 && <><h3>第 1 步：检查环境</h3>
        <p>将检查本机 OpenSSH 工具。首次连接仍遵循当前 Host Key 策略。</p>
        <p><strong>{host.username}@{host.hostname}:{host.port}</strong></p>
        {tools && <p>{tools.sshVersion}</p>}
        <div className="form-actions"><button type="button" className="primary" disabled={busy}
          onClick={() => void checkTools()}>检查并继续</button></div></>}
      {step === 2 && <><h3>第 2 步：选择或生成密钥</h3>
        <label className="check"><input type="checkbox" checked={generate} disabled={busy}
          onChange={(event) => { setGenerate(event.target.checked); setKey(null); }} />生成新的 Ed25519 密钥</label>
        <Field label="私钥路径" value={privateKeyPath} disabled={busy}
          set={(value) => { setPrivateKeyPath(value); setKey(null); }} />
        <small className="field-hint">不会覆盖已有密钥；不会把私钥上传到服务器。当前 MVP 仅支持无口令私钥。</small>
        <div className="form-actions"><button type="button" disabled={busy} onClick={() => setStep(1)}>上一步</button>
          <button type="button" className="primary" disabled={busy || !privateKeyPath.trim()}
            onClick={() => void prepare()}>准备密钥</button></div></>}
      {step === 3 && <><h3>第 3 步：部署公钥</h3>
        <p>将使用服务器当前认证方式连接类 Unix 远端，幂等追加到 <code>~/.ssh/authorized_keys</code>。</p>
        <small className="field-hint">当前认证为 {host.auth.type}。密码认证使用本地 DPAPI 密文；私钥或 Agent 认证使用非交互模式。</small>
        {key && <p>密钥：{key.keyType}<br />指纹：<code>{key.fingerprint}</code></p>}
        <div className="form-actions"><button type="button" disabled={busy} onClick={() => setStep(2)}>上一步</button>
          <button type="button" className="primary" disabled={busy} onClick={() => void deploy()}>部署公钥</button></div></>}
      {step === 4 && <><h3>第 4 步：验证私钥登录</h3>
        <p>将创建全新的 SSH 连接，并强制 <code>BatchMode=yes</code>、只允许公钥认证。</p>
        {deployment && <p>{deployment.disposition === "inserted" ? "远端新增了公钥" : "远端已存在公钥"}</p>}
        <div className="form-actions"><button type="button" disabled={busy} onClick={() => setStep(3)}>上一步</button>
          <button type="button" className="primary" disabled={busy} onClick={() => void verify()}>验证登录</button></div></>}
      {step === 5 && <><h3>第 5 步：确认切换</h3>
        <p>验证已成功。切换为私钥认证会删除本地保存的加密密码；若不勾选，将保留密码认证，仅完成远端公钥部署。</p>
        {key && <p>私钥：<code>{key.privateKeyPath}</code><br />指纹：<code>{key.fingerprint}</code></p>}
        {host.auth.type === "password" && <label className="check"><input type="checkbox" checked={removePassword} disabled={busy}
          onChange={(event) => setRemovePassword(event.target.checked)} />删除本地保存的加密密码并切换为私钥认证</label>}
        <div className="form-actions"><button type="button" disabled={busy} onClick={() => setStep(4)}>上一步</button>
          <button type="button" className="primary" disabled={busy} onClick={() => void commit()}>
            {host.auth.type === "password" && !removePassword ? "保留密码并完成" : "切换为私钥认证"}</button></div></>}
    </section>
    {status && <p role="status" className="field-hint">{status}</p>}
    {error && <p role="alert" className="form-error">{error}</p>}
  </Modal>;
}
