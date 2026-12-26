import type { FormEvent } from "react";
import type { Host, Tunnel, TunnelForm, TunnelType } from "../../types";
import { browserPreviewUrl, isBrowserLoopbackHost, parseBrowserAccess } from "../../browserAccess";
import { Field, Modal } from "../Modal";

export function TunnelFormModal({ editing, form, setForm, hosts, advancedMode,
  showAdvanced, setShowAdvanced, conflict, error, close, save, remove, randomPort }: {
  editing: string | null; form: TunnelForm; setForm: (form: TunnelForm) => void; hosts: Host[];
  advancedMode: boolean; showAdvanced: boolean; setShowAdvanced: (show: boolean) => void;
  conflict?: Tunnel; error: string; close: () => void; save: (event: FormEvent) => void;
  remove: (name: string) => Promise<void>; randomPort: () => Promise<void>;
}) {
  const patch = (value: Partial<TunnelForm>) => setForm({ ...form, ...value });
  const remote = form.kind === "remote";
  const dynamic = form.kind === "dynamic";
  const local = form.kind === "local";
  const browserPreview = local && isBrowserLoopbackHost(form.localHost)
    ? browserPreviewUrl(form.localHost, form.localPort, form.browserPath) : null;
  const browserPathInvalid = local && form.browserPath.trim() !== ""
    && parseBrowserAccess(form.browserPath) === null;
  const browserHostUnsupported = local && !isBrowserLoopbackHost(form.localHost);
  const mode = (kind: TunnelType, title: string, detail: string) => <button type="button"
    className={`mode-btn ${form.kind === kind ? "active" : ""}`}
    onClick={() => patch(form.kind === kind ? { kind } : { kind, gatewayPorts: false })}>
    <strong>{title}</strong><small>{detail}</small></button>;
  return <Modal title={editing ? "编辑 Tunnel" : "新建 Tunnel"} close={close}>
    <form onSubmit={save} onKeyDown={(event) => {
      if (event.key !== "Enter" || !(event.target instanceof HTMLInputElement)) return;
      if (event.target.type === "checkbox" || event.nativeEvent.isComposing || event.keyCode === 229) return;
      event.preventDefault();
      if (!event.repeat && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
        event.currentTarget.requestSubmit();
      }
    }}>
      {advancedMode && <><label>转发模式</label><div className="mode-selector">
        {mode("local", "本地端口转发 (-L)", "将远端内网端口映射到本机")}
        {mode("dynamic", "SOCKS5 代理 (-D)", "开放全功能动态代理网关")}
        {mode("remote", "远程反向转发 (-R)", "将 SSH 服务端绑定端口转发到本地服务")}
      </div></>}
      <Field label="名称 (用于标记区分)" value={form.name} set={(name) => patch({ name })} />
      <label>连接目标服务器<select value={form.hostName} required
        onChange={(event) => patch({ hostName: event.target.value })}>
        <option value="" disabled>选择服务器</option>
        {hosts.map((host) => <option key={host.id} value={host.name}>{host.name} ({host.username}@{host.hostname})</option>)}
      </select></label>
      <div className="pair">{remote ? <Field label="本地目标地址" value={form.reverseLocalHost}
        set={(reverseLocalHost) => patch({ reverseLocalHost })} /> : <><label>本地监听地址<input
          list="tunnel-local-host-options"
          value={dynamic ? form.dynamicListenHost : form.localHost} required
          onChange={(event) => patch(dynamic
            ? { dynamicListenHost: event.target.value }
            : { localHost: event.target.value })} /></label>
          <datalist id="tunnel-local-host-options">
            <option value="127.0.0.1">127.0.0.1 (仅本机 IPv4)</option>
            <option value="::1">::1 (仅本机 IPv6)</option>
            <option value="0.0.0.0">0.0.0.0 (所有 IPv4 网卡)</option>
            <option value="::">:: (所有 IPv6 网卡)</option>
            <option value="localhost">localhost (本机回环)</option>
          </datalist></>}<div className="field-with-button">{remote ? <label>本地目标端口<input
            type="number" min={1} max={65535} step={1} required value={form.reverseLocalPort}
            placeholder="请输入本机目标端口，如 8080"
            onChange={(event) => patch({ reverseLocalPort: event.target.value })} /></label> : <Field
            label={dynamic ? "本地 SOCKS5 监听端口" : "本地监听端口"}
            type="number" min={1} max={65535} step={1}
            value={dynamic ? form.dynamicListenPort : form.localPort}
            set={(value) => patch(dynamic
              ? { dynamicListenPort: Number(value) }
              : { localPort: Number(value) })} />}
        {!remote && <button type="button" className="inline-random-btn" title="随机分配一个空闲端口（仅填写，不保存）"
          onClick={() => void randomPort()}>随机</button>}</div></div>
      {conflict && !remote && <small className="field-hint field-hint-warn">
        本地端口 {dynamic ? form.dynamicListenHost : form.localHost}:{dynamic ? form.dynamicListenPort : form.localPort} 已被转发「{conflict.name}」占用，两者无法同时启动，请改用其它端口。
      </small>}
      {dynamic ? <div className="auth-hint-card"><p><strong>SOCKS5 动态代理使用提示：</strong></p>
        <p>启动后配置 <code>socks5://{form.dynamicListenHost}:{form.dynamicListenPort}</code> 即可通过远端服务器访问网络。</p>
      </div> : <div className="pair"><Field
        label={remote ? "远程绑定地址 (通常 0.0.0.0 或 127.0.0.1)" : "远端目标主机"}
        value={remote ? form.reverseRemoteHost : form.remoteHost}
        set={(value) => patch(remote ? { reverseRemoteHost: value } : { remoteHost: value })} />
        <Field label={remote ? "远程绑定端口 (SSH 服务端监听)" : "远端目标端口"} type="number"
          min={1} max={65535} step={1}
          value={remote ? form.reverseRemotePort : form.remotePort}
          set={(value) => patch(remote
            ? { reverseRemotePort: Number(value) }
            : { remotePort: Number(value) })} /></div>}
      {remote && <div className="auth-hint-card">
        <p><strong>方向预览：</strong><code>远端 B ({form.reverseRemoteHost}:{form.reverseRemotePort}) → 本机 ({form.reverseLocalHost}:{form.reverseLocalPort || "未填"})</code></p>
        <p><strong>Remote 监听范围由 SSH 服务端决定：</strong><code>0.0.0.0</code> 等非回环绑定需要服务端 <code>sshd</code> 允许 <code>GatewayPorts</code>；本控件不会改写本地目标地址。</p>
      </div>}
      {local && <div className="browser-access">
        <Field label="访问路径 / 安全码（可选）" value={form.browserPath} required={false}
          set={(browserPath) => patch({ browserPath })} />
        <small className="field-hint">
          留空则打开基础地址；可填相对路径（如 <code>0bf9b742cb</code>），
          也可直接粘贴完整访问 URL，主机和端口会替换为本地监听。
        </small>
        {browserHostUnsupported && <small className="field-hint field-hint-warn">
          当前本地监听地址不是回环地址，暂不支持用浏览器打开。
        </small>}
        {browserPathInvalid && <small className="field-hint field-hint-warn">
          访问路径格式无效，仅支持 http/https 路径。
        </small>}
        {browserPreview && <small className="field-hint">打开地址预览：<code>{browserPreview}</code></small>}
      </div>}
      {(!advancedMode || form.kind === "local") && <label className="check"><input type="checkbox"
        checked={form.autoOpenBrowser} onChange={(event) => patch({ autoOpenBrowser: event.target.checked })} />
        启动成功后自动打开系统默认浏览器</label>}
      <label className="check"><input type="checkbox" checked={form.autoStart}
        onChange={(event) => patch({ autoStart: event.target.checked })} />
        应用启动时自动启动</label>
      <label className="check"><input type="checkbox" checked={form.autoReconnect}
        onChange={(event) => patch({ autoReconnect: event.target.checked })} />
        异常断开后自动重连</label>
      {advancedMode && <div className="accordion-section"><button type="button" className="accordion-toggle"
        onClick={() => setShowAdvanced(!showAdvanced)}><span>{showAdvanced ? "▼" : "▶"} 隧道高级参数</span></button>
        {showAdvanced && <div className="accordion-content">
          {form.kind === "local" && <><label className="check"><input type="checkbox" checked={form.gatewayPorts}
            onChange={(event) => patch({ gatewayPorts: event.target.checked })} />
            开启网关端口转发 (-g / GatewayPorts，允许局域网设备连接本地监听端口)</label>
            {form.gatewayPorts && isBrowserLoopbackHost(form.localHost) && <small className="field-hint field-hint-warn">
              当前监听地址是回环地址，-g 不会让局域网设备访问；如需共享请把本地监听地址改为 0.0.0.0。
            </small>}</>}
          <label>自定义 OpenSSH 选项 (-o 参数，每行一条)<textarea rows={2}
            value={form.customOptionsText} placeholder="AddressFamily=inet"
            onChange={(event) => patch({ customOptionsText: event.target.value })} /></label>
        </div>}
      </div>}
      {error && <p className="form-error" role="alert">{error}</p>}
      {remote && <p className="field-hint">流量方向：远端 B({form.remoteHost}:{form.remotePort}) -&gt; 本机({form.localHost}:{form.reverseLocalPort})</p>}
      <div className="form-actions tunnel-form-footer">{editing && <button type="button" className="danger"
        onClick={() => void remove(editing)}>删除 Tunnel</button>}
        <div className="tunnel-form-decisions">
          <button type="button" className="outline" onClick={close}>取消</button>
          <button type="submit" className="primary">确认</button>
        </div>
      </div>
    </form>
  </Modal>;
}
