import { useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { AuthType, Host, HostForm } from "../../types";
import { Field, Modal } from "../Modal";

export function HostFormModal({ editing, form, setForm, hosts, advancedMode,
  showAdvanced, setShowAdvanced, supportsPasswordAuth, platform, error, close, save, remove,
  configureKey }: {
  editing: string | null; form: HostForm; setForm: (form: HostForm) => void; hosts: Host[];
  advancedMode: boolean; showAdvanced: boolean; setShowAdvanced: (show: boolean) => void;
  supportsPasswordAuth: boolean; platform: string; error: string; close: () => void;
  save: (event: FormEvent) => void; remove: (name: string) => Promise<void>;
  configureKey?: () => void;
}) {
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<{ ok: boolean; text: string } | null>(null);
  const testRequestIdRef = useRef(0);
  const patch = (value: Partial<HostForm>) => {
    testRequestIdRef.current += 1;
    setTestResult(null);
    setForm({ ...form, ...value });
  };
  const testConnection = async () => {
    const requestId = testRequestIdRef.current + 1;
    testRequestIdRef.current = requestId;
    setTesting(true);
    setTestResult(null);
    try {
      const original = editing ? hosts.find((item) => item.name === editing) : undefined;
      const options = form.customOptionsText.split("\n").map((item) => item.trim()).filter(Boolean);
      const input = {
        name: form.name || form.hostname,
        hostname: form.hostname,
        port: Number(form.port),
        username: form.username,
        authType: form.authType,
        password: form.password || null,
        privateKey: form.privateKey || null,
        jumpHostId: advancedMode ? form.jumpHostId || null : original?.jump_host_id ?? null,
        proxyCommand: advancedMode ? form.proxyCommand || null : original?.proxy_command ?? null,
        identitiesOnly: advancedMode ? form.identitiesOnly : original?.identities_only ?? true,
        certificateFile: advancedMode ? form.certificateFile || null : original?.certificate_file ?? null,
        compression: advancedMode ? form.compression : original?.compression ?? false,
        customOptions: advancedMode ? (options.length ? options : null) : original?.custom_options?.length ? original.custom_options : null,
        enabled: form.enabled,
      };
      const message = await invoke<string>("test_host_connection", {
        input,
        originalName: editing,
      });
      if (requestId === testRequestIdRef.current) setTestResult({ ok: true, text: message });
    } catch (err) {
      if (requestId === testRequestIdRef.current) setTestResult({ ok: false, text: String(err) });
    } finally {
      if (requestId === testRequestIdRef.current) setTesting(false);
    }
  };
  return <Modal title={editing ? "编辑服务器" : "添加服务器"} close={close}>
    <form onSubmit={save}>
      <Field label="名称 (用于区分识别)" value={form.name} set={(name) => patch({ name })} />
      <Field label="服务器主机地址 (IP 或域名)" value={form.hostname} set={(hostname) => patch({ hostname })} />
      <div className="pair"><Field label="SSH 端口" value={form.port} type="number"
        min={1} max={65535} step={1} set={(port) => patch({ port: Number(port) })} />
        <Field label="SSH 用户名" value={form.username} set={(username) => patch({ username })} /></div>
      <label>认证方式<select value={form.authType}
        onChange={(event) => patch({ authType: event.target.value as AuthType })}>
        <option value="private_key">私钥文件 (.pem / id_rsa / id_ed25519)</option>
        <option value="ssh_agent">SSH Agent (系统后台密钥代理)</option>
        {(supportsPasswordAuth || form.authType === "password") && <option value="password">
          {supportsPasswordAuth ? "密码 (由 Windows DPAPI 加密保存)" : "密码 (当前平台不支持)"}
        </option>}
      </select></label>
      {!supportsPasswordAuth && <small className="field-hint">
        当前平台（{platform || "非 Windows"}）无法安全保存密码，请使用 SSH Agent 或私钥认证。
      </small>}
      {form.authType === "ssh_agent" && <div className="auth-hint-card"><p><strong>使用说明：</strong>
        此模式直接复用系统加载的 SSH 私钥，无需在本软件输入密码。</p>
        <p>需确保本机已运行 <code>ssh-agent</code> 服务并执行过 <code>ssh-add</code>。</p></div>}
      {form.authType === "private_key" && <div><Field label="私钥路径" value={form.privateKey}
        set={(privateKey) => patch({ privateKey })} /><small className="field-hint">
        例如：C:\Users\Admin\.ssh\id_rsa 或 /Users/name/.ssh/id_ed25519</small></div>}
      {form.authType === "password" && <div><Field label="登录密码" type="password" value={form.password}
        set={(password) => patch({ password })} /><small className="field-hint">
        密码将通过系统本地安全凭据（Windows DPAPI）加密存储</small></div>}
      <label className="check"><input type="checkbox" checked={form.enabled}
        onChange={(event) => patch({ enabled: event.target.checked })} />启用服务器</label>
      {advancedMode && <div className="accordion-section">
        <button type="button" className="accordion-toggle" onClick={() => setShowAdvanced(!showAdvanced)}>
          <span>{showAdvanced ? "▼" : "▶"} 高级设置（跳板机、证书、网络优化与自定义参数）</span>
        </button>
        {showAdvanced && <div className="accordion-content">
          <label>跳板机 / 堡垒机<select value={form.jumpHostId}
            onChange={(event) => patch({ jumpHostId: event.target.value })}>
            <option value="">无（直连此服务器）</option>
            {hosts.filter((host) => host.enabled && !host.jump_host_id && host.name !== editing).map((host) => <option key={host.id} value={host.id}>
              {host.name} ({host.username}@{host.hostname}:{host.port})</option>)}
          </select></label><small className="field-hint">本机先连接跳板机，再经跳板机登录此服务器。两台服务器分别使用各自的认证和主机指纹。</small>
          <Field label="前置代理命令 (ProxyCommand，可选)" required={false} value={form.proxyCommand}
            set={(proxyCommand) => patch({ proxyCommand })} />
          <Field label="SSH 证书文件路径 (CertificateFile，可选)" required={false} value={form.certificateFile}
            set={(certificateFile) => patch({ certificateFile })} />
          <div className="pair-checks"><label className="check"><input type="checkbox" checked={form.identitiesOnly}
            onChange={(event) => patch({ identitiesOnly: event.target.checked })} />
            严格只用指定私钥 (IdentitiesOnly，防 Agent 密钥过多被拒)</label>
            <label className="check"><input type="checkbox" checked={form.compression}
              onChange={(event) => patch({ compression: event.target.checked })} />
              启用数据流压缩 (-C / Compression，优化弱网高延迟)</label></div>
          <label>自定义 OpenSSH 参数 (-o 键值对，每行一个)<textarea rows={3}
            value={form.customOptionsText} placeholder="PubkeyAcceptedKeyTypes=+ssh-rsa&#10;IPQoS=throughput"
            onChange={(event) => patch({ customOptionsText: event.target.value })} /></label>
        </div>}
      </div>}
      {testResult && <p className={testResult.ok ? "field-hint" : "form-error"} role="status">{testResult.text}</p>}
      {error && <p className="form-error" role="alert">{error}</p>}
      <div className="form-actions">{editing && <button type="button" className="danger"
        onClick={() => void remove(editing)}>删除服务器</button>}
        <button type="button" disabled={testing || !form.hostname.trim() || !form.username.trim()}
          onClick={() => void testConnection()}>{testing ? "测试中..." : "测试连接"}</button>
        {editing && configureKey && <button type="button" onClick={configureKey}>配置密钥登录</button>}
        <button className="primary submit" style={{ marginLeft: editing ? "0" : "auto" }}>保存服务器</button>
      </div>
    </form>
  </Modal>;
}
