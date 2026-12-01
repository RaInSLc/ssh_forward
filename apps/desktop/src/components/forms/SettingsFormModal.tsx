import type { FormEvent } from "react";
import { hostKeyPolicyLabels } from "../../appDefaults";
import type { HostKeyPolicy, SettingsForm } from "../../types";
import { Field, Modal } from "../Modal";

export function SettingsFormModal({ form, update, configPath, setConfigPath, knownHostsPath,
  configMessage, configBusy, error, close, save, validateConfig, switchConfig }: {
  form: SettingsForm; update: (patch: Partial<SettingsForm>) => void; knownHostsPath?: string;
  configPath: string; setConfigPath: (path: string) => void; configMessage: string;
  configBusy: boolean;
  error: string; close: () => void; save: (event: FormEvent) => void;
  validateConfig: () => Promise<void>; switchConfig: () => Promise<void>;
}) {
  return <Modal title="全局网络与连接保活设置" close={close}><form onSubmit={save}>
    <Field label="配置文件路径" value={configPath} set={setConfigPath} disabled={configBusy} />
    <small className="field-hint">切换配置前必须停止所有 Tunnel；成功切换后下次启动会继续使用该路径。
      修改路径后需点击“切换配置”；“保存全局设置”只保存下方网络参数。</small>
    <div className="form-actions"><button type="button" disabled={configBusy}
      onClick={() => void validateConfig()}>校验配置</button>
      <button type="button" disabled={configBusy} onClick={() => void switchConfig()}>切换配置</button></div>
    {configMessage && <p className="field-hint" role="status">{configMessage}</p>}
    <div className="pair"><Field label="心跳探针周期 (ServerAliveInterval，秒)" type="number"
      min={0} max={65535} step={1} value={form.serverAliveIntervalSeconds}
      set={(value) => update({ serverAliveIntervalSeconds: Number(value) })} />
      <Field label="探针最大未响应次数 (ServerAliveCountMax)" type="number"
        min={0} max={65535} step={1} value={form.serverAliveCountMax}
        set={(value) => update({ serverAliveCountMax: Number(value) })} /></div>
    <small className="field-hint" style={{ marginBottom: "12px" }}>每隔 N 秒发送探针保持连接活跃，连续未响应则判定断开。</small>
    <div className="pair"><Field label="连接超时时间 (ConnectTimeout，秒)" type="number"
      min={1} max={65535} step={1} value={form.connectTimeoutSeconds}
      set={(value) => update({ connectTimeoutSeconds: Number(value) })} /></div>
    <label>主机密钥校验策略 (StrictHostKeyChecking)<select value={form.hostKeyPolicy}
      onChange={(event) => update({ hostKeyPolicy: event.target.value as HostKeyPolicy })}>
      {(Object.keys(hostKeyPolicyLabels) as HostKeyPolicy[]).map((policy) => <option key={policy} value={policy}>
        {hostKeyPolicyLabels[policy]}</option>)}</select></label>
    {form.hostKeyPolicy === "insecure" ? <p className="form-error" role="alert">
      当前策略不校验主机密钥：无法察觉中间人攻击，服务器更换密钥时也不会拒绝连接。
    </p> : <small className="field-hint">可信主机记录保存在应用私有文件：{knownHostsPath ?? "（随配置文件同目录）"}</small>}
    <div className="pair-checks" style={{ marginTop: "8px" }}><label className="check"><input type="checkbox"
      checked={form.tcpKeepAlive} onChange={(event) => update({ tcpKeepAlive: event.target.checked })} />
      启用系统 TCP 层保活 (TCPKeepAlive)</label><label className="check"><input type="checkbox"
      checked={form.compression} onChange={(event) => update({ compression: event.target.checked })} />
      全局开启数据流压缩 (-C / Compression)</label></div>
    {error && <p className="form-error" role="alert">{error}</p>}
    <div className="form-actions"><button className="primary submit" disabled={configBusy}
      style={{ marginLeft: "auto" }}>保存全局设置</button></div>
  </form></Modal>;
}
