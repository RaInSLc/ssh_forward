import { useEffect, useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { hostKeyPolicyLabels } from "../../appDefaults";
import type { AppPreferences, HostKeyPolicy, SettingsForm, SshConfigHostCandidate } from "../../types";
import { Field, Modal } from "../Modal";
import { StartupAuthorization } from "./StartupAuthorization";

export function SettingsFormModal({ form, update, configPath, setConfigPath, knownHostsPath,
  activePath, activeGeneration, activeEpoch, switchingConfig = false, allowStartup, setAllowStartup,
  configMessage, configBusy, error, close, save, validateConfig, switchConfig, onHostsImported }: {
  form: SettingsForm; update: (patch: Partial<SettingsForm>) => void; knownHostsPath?: string;
  activePath?: string; activeGeneration?: number; activeEpoch?: number; switchingConfig?: boolean;
  configPath: string; setConfigPath: (path: string) => void; configMessage: string;
  configBusy: boolean;
  allowStartup: boolean; setAllowStartup: (checked: boolean) => void;
  error: string; close: () => void; save: (event: FormEvent) => void;
  validateConfig: () => Promise<void>; switchConfig: () => Promise<void>;
  onHostsImported: () => Promise<void>;
}) {
  const [prefs, setPrefs] = useState<AppPreferences>({ closeToTray: true, autoLaunch: false });
  const [prefsMessage, setPrefsMessage] = useState("");
  const [importCandidates, setImportCandidates] = useState<SshConfigHostCandidate[]>([]);
  const [toolsMessage, setToolsMessage] = useState("");
  const [toolsBusy, setToolsBusy] = useState(false);
  const prefsDirtyRef = useRef(false);
  const prefsRequestIdRef = useRef(0);
  const scanRequestIdRef = useRef(0);

  useEffect(() => {
    scanRequestIdRef.current += 1;
    setImportCandidates([]);
    setToolsBusy(false);
  }, [activePath]);

  useEffect(() => {
    const requestId = ++prefsRequestIdRef.current;
    void invoke<AppPreferences>("get_app_preferences")
      .then((loaded) => {
        if (loaded && !prefsDirtyRef.current && requestId === prefsRequestIdRef.current) setPrefs(loaded);
      })
      .catch(() => { /* 测试或受限环境下保持默认值 */ });
  }, []);

  const updateAppPref = async (patch: Partial<AppPreferences>) => {
    const previous = prefs;
    const next = { ...prefs, ...patch };
    prefsDirtyRef.current = true;
    const requestId = ++prefsRequestIdRef.current;
    setPrefs(next);
    setPrefsMessage("");
    try {
      const saved = await invoke<AppPreferences>("save_app_preferences", { prefs: next });
      if (requestId !== prefsRequestIdRef.current) return;
      if (saved) setPrefs(saved);
      prefsDirtyRef.current = false;
      setPrefsMessage("桌面运行偏好已保存");
    } catch (err) {
      if (requestId !== prefsRequestIdRef.current) return;
      setPrefs(previous);
      prefsDirtyRef.current = false;
      setPrefsMessage(`保存桌面偏好失败：${String(err)}`);
      const rereadId = ++prefsRequestIdRef.current;
      void invoke<AppPreferences>("get_app_preferences")
        .then((loaded) => {
          if (loaded && !prefsDirtyRef.current && rereadId === prefsRequestIdRef.current) setPrefs(loaded);
        })
        .catch(() => { /* 重读失败时保留回滚后的快照 */ });
    }
  };

  const scanSshConfig = async () => {
    const scanId = ++scanRequestIdRef.current;
    setToolsBusy(true);
    setToolsMessage("");
    try {
      const list = await invoke<SshConfigHostCandidate[]>("import_ssh_config_hosts");
      if (scanId !== scanRequestIdRef.current) return;
      setImportCandidates(list);
      setToolsMessage(list.length ? `已从 ~/.ssh/config 发现 ${list.length} 台主机，可点击单条导入` : "~/.ssh/config 中没有可导入的主机条目");
    } catch (err) {
      if (scanId !== scanRequestIdRef.current) return;
      setToolsMessage(String(err));
    } finally {
      if (scanId === scanRequestIdRef.current) setToolsBusy(false);
    }
  };

  const importOneHost = async (item: SshConfigHostCandidate) => {
    if (switchingConfig || !activePath) {
      setToolsMessage("当前配置尚未就绪或正在切换中，请稍后再导入");
      return;
    }
    setToolsBusy(true);
    try {
      await invoke("create_host", {
        expectedPath: activePath,
        expectedGeneration: activeGeneration,
        input: {
          name: item.name,
          hostname: item.hostname,
          port: item.port,
          username: item.username,
          authType: item.privateKey ? "private_key" : "ssh_agent",
          privateKey: item.privateKey ?? null,
          password: null,
          jumpHostId: null,
          proxyCommand: null,
          identitiesOnly: true,
          certificateFile: null,
          compression: false,
          customOptions: null,
          enabled: true,
        },
      });
      setImportCandidates((list) => list.filter((entry) => entry.name !== item.name));
      setToolsMessage(`已导入主机：${item.name}`);
      await onHostsImported();
    } catch (err) {
      setToolsMessage(`导入 ${item.name} 失败：${String(err)}`);
    } finally {
      setToolsBusy(false);
    }
  };

  const exportSanitized = async () => {
    setToolsBusy(true);
    setToolsMessage("");
    try {
      const json = await invoke<string>("export_sanitized_config");
      try {
        await navigator.clipboard.writeText(json);
        setToolsMessage("已复制脱敏配置 JSON。已移除凭据、密钥路径、服务访问路径和自定义 SSH 参数，需重新配置认证。");
      } catch {
        const blob = new Blob([json], { type: "application/json" });
        const url = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = url;
        link.download = "ssh-forward-config-sanitized.json";
        link.click();
        URL.revokeObjectURL(url);
        setToolsMessage("已下载脱敏配置文件。已移除凭据、密钥路径、服务访问路径和自定义 SSH 参数，需重新配置认证。");
      }
    } catch (err) {
      setToolsMessage(`导出脱敏配置失败：${String(err)}`);
    } finally {
      setToolsBusy(false);
    }
  };

  return <Modal title="全局网络与连接保活设置" close={close}><form onSubmit={save}>
    <Field label="配置文件路径" value={configPath} set={setConfigPath} disabled={configBusy} />
    <small className="field-hint">切换前请停止所有转发。新文件默认只加载，重选当前文件只刷新并保留已有授权。下次启动沿用该路径。</small>
    <StartupAuthorization epoch={activeEpoch} generation={activeGeneration}
      disabled={configBusy || !activePath || configPath.trim() !== activePath}
      resetChoice={() => setAllowStartup(false)} />
    <label className="check switch-approval"><input type="checkbox" disabled={configBusy}
      checked={allowStartup} onChange={(event) => setAllowStartup(event.target.checked)} />
      预览并授权此配置自动启动转发</label>
    <small className="field-hint">旧版配置或外部更改的链路需重新授权。勾选后点“切换配置”核对指纹策略与信任库。
      当前文件的新授权下次启动生效。“保存全局设置”只修改下方网络参数。</small>
    <div className="form-actions"><button type="button" disabled={configBusy}
      onClick={() => void validateConfig()}>校验配置</button>
      <button type="button" disabled={configBusy} onClick={() => void switchConfig()}>切换配置</button>
      <button type="button" disabled={toolsBusy} onClick={() => void scanSshConfig()}>从 ~/.ssh/config 导入</button>
      <button type="button" disabled={toolsBusy} onClick={() => void exportSanitized()}>导出脱敏配置</button>
    </div>
    {configMessage && <p className="field-hint" role="status">{configMessage}</p>}
    {toolsMessage && <p className="field-hint" role="status">{toolsMessage}</p>}
    {importCandidates.length > 0 && <div className="ssh-import-list">
      {importCandidates.map((item) => <div className="ssh-import-item" key={item.name}>
        <span><strong>{item.name}</strong> ({item.username}@{item.hostname}:{item.port})</span>
        <button type="button" className="btn-sm" disabled={toolsBusy || switchingConfig || !activePath}
          onClick={() => void importOneHost(item)}>导入</button>
      </div>)}
    </div>}
    <div className="pair-checks" style={{ margin: "8px 0 12px" }}>
      <label className="check"><input type="checkbox" checked={prefs.closeToTray}
        onChange={(event) => void updateAppPref({ closeToTray: event.target.checked })} />
        关闭窗口时最小化到系统托盘（保持后台转发不断开）</label>
      <label className="check"><input type="checkbox" checked={prefs.autoLaunch}
        onChange={(event) => void updateAppPref({ autoLaunch: event.target.checked })} />
        开机自动启动（静默驻留系统托盘）</label>
    </div>
    {prefsMessage && <p className="field-hint" role="status">{prefsMessage}</p>}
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
