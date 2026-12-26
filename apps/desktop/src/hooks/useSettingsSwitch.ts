import { useRef, useState, type FormEvent, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import { newSettings, settingsFromSnapshot } from "../appDefaults";
import type { Action, SettingsForm, Snapshot } from "../types";

const validInteger = (value: number, min: number) =>
  Number.isInteger(value) && value >= min && value <= 65535;

export function useSettingsSwitch({
  snapshot,
  action,
  loadData,
  switchingConfigRef,
  onSwitchedSnapshot,
  onFormError,
  onClosePanel,
}: {
  snapshot: Snapshot | null;
  action: Action;
  loadData: () => Promise<Snapshot | undefined>;
  switchingConfigRef: RefObject<boolean>;
  onSwitchedSnapshot: (next: Snapshot) => void;
  onFormError: (message: string) => void;
  onClosePanel: () => void;
}) {
  const [settingsForm, setSettingsForm] = useState<SettingsForm>(newSettings);
  const [configPath, setConfigPath] = useState("");
  const [configMessage, setConfigMessage] = useState("");
  const [validatingConfig, setValidatingConfig] = useState(false);
  const [switchingConfig, setSwitchingConfig] = useState(false);

  const settingsDirty = useRef(false);
  const settingsInstanceRef = useRef(0);
  const settingsBaseRef = useRef<{ path?: string; generation?: number }>({});
  const settingsSnapshotRef = useRef<SettingsForm | null>(null);
  const dirtyFieldsRef = useRef<Set<keyof SettingsForm>>(new Set());
  const switchRequestIdRef = useRef(0);
  const configRequestId = useRef(0);

  const openSettings = () => {
    settingsDirty.current = false;
    dirtyFieldsRef.current.clear();
    settingsInstanceRef.current += 1;
    settingsBaseRef.current = { path: snapshot?.path, generation: snapshot?.configGeneration };
    settingsSnapshotRef.current = snapshot ? settingsFromSnapshot(snapshot.config.settings) : null;
    if (snapshot) {
      setSettingsForm(settingsFromSnapshot(snapshot.config.settings));
      setConfigPath(snapshot.path);
    }
    setConfigMessage("");
  };

  const syncFromSnapshot = (res: Snapshot, isPanelOpen: boolean) => {
    if (!res.config?.settings || settingsDirty.current) return;
    const loadedSettings = settingsFromSnapshot(res.config.settings);
    setSettingsForm(loadedSettings);
    // 未编辑状态收到轮询或首次回填时，一并更新草稿路径、修订与设置基线，防止后续编辑带入过时基线。
    if (isPanelOpen || !settingsBaseRef.current.path) {
      settingsBaseRef.current = { path: res.path, generation: res.configGeneration };
      settingsSnapshotRef.current = loadedSettings;
      if (isPanelOpen) {
        setConfigPath((current) => (current.trim() ? current : res.path));
      }
    }
  };

  const updateSettings = (patch: Partial<SettingsForm>) => {
    settingsDirty.current = true;
    for (const key of Object.keys(patch) as (keyof SettingsForm)[]) {
      dirtyFieldsRef.current.add(key);
    }
    setSettingsForm((current) => ({ ...current, ...patch }));
  };

  const cancelPendingValidation = () => {
    configRequestId.current += 1;
    setValidatingConfig(false);
    settingsInstanceRef.current += 1;
  };

  const saveSettings = async (event: FormEvent) => {
    event.preventDefault();
    onFormError("");
    const instanceId = settingsInstanceRef.current;
    const base = settingsBaseRef.current;
    if (!base.path) {
      onFormError("配置尚未就绪，请等待同步或切换有效配置后再保存。");
      return;
    }
    if (
      snapshot &&
      snapshot.path === base.path &&
      settingsSnapshotRef.current !== null
    ) {
      const latestSettings = settingsFromSnapshot(snapshot.config.settings);
      const baseline = settingsSnapshotRef.current;
      const uneditedConflict = (Object.keys(latestSettings) as (keyof SettingsForm)[]).some(
        (key) => !dirtyFieldsRef.current.has(key) && latestSettings[key] !== baseline[key],
      );
      if (uneditedConflict) {
        onFormError("配置中的策略或其他设置已在外部变更，请关闭并重开设置核对后再保存。");
        return;
      }
    }
    if (
      !validInteger(Number(settingsForm.connectTimeoutSeconds), 1) ||
      !validInteger(Number(settingsForm.serverAliveIntervalSeconds), 0) ||
      !validInteger(Number(settingsForm.serverAliveCountMax), 0)
    ) {
      onFormError("保存设置失败：连接与保活参数必须是有效整数，连接超时至少为 1 秒。");
      return;
    }
    if (
      settingsForm.hostKeyPolicy === "insecure" &&
      !window.confirm("关闭主机密钥校验后存在中间人攻击风险。确定继续吗？")
    ) {
      return;
    }
    const input = {
      hostKeyPolicy: settingsForm.hostKeyPolicy,
      connectTimeoutSeconds: Number(settingsForm.connectTimeoutSeconds),
      serverAliveIntervalSeconds: Number(settingsForm.serverAliveIntervalSeconds),
      serverAliveCountMax: Number(settingsForm.serverAliveCountMax),
      tcpKeepAlive: settingsForm.tcpKeepAlive,
      compression: settingsForm.compression,
    };
    const error = await action("save_settings", {
      input,
      expectedPath: base.path,
      expectedGeneration: base.generation,
    });
    if (instanceId !== settingsInstanceRef.current) return;
    if (error) {
      onFormError(`保存设置失败：${error}`);
    } else {
      settingsDirty.current = false;
      dirtyFieldsRef.current.clear();
      onClosePanel();
    }
  };

  const validateConfigPath = async () => {
    const requestId = ++configRequestId.current;
    const path = configPath;
    setValidatingConfig(true);
    try {
      const message = await invoke<string>("validate_config", { path });
      if (requestId === configRequestId.current && path === configPath) setConfigMessage(message);
    } catch (error) {
      if (requestId === configRequestId.current) setConfigMessage(`配置校验失败：${String(error)}`);
    } finally {
      if (requestId === configRequestId.current) setValidatingConfig(false);
    }
  };

  const switchConfigPath = async (beforeSwitch: () => void, onSwitchError: () => void) => {
    const switchId = ++switchRequestIdRef.current;
    beforeSwitch();
    switchingConfigRef.current = true;
    setSwitchingConfig(true);
    try {
      const next = await invoke<Snapshot>("set_config_path", { path: configPath });
      if (switchId !== switchRequestIdRef.current) return;
      settingsBaseRef.current = { path: next.path, generation: next.configGeneration };
      settingsSnapshotRef.current = settingsFromSnapshot(next.config.settings);
      settingsDirty.current = false;
      dirtyFieldsRef.current.clear();
      setSettingsForm(settingsFromSnapshot(next.config.settings));
      setConfigPath(next.path);
      onSwitchedSnapshot(next);
      onFormError("");
      setConfigMessage("配置已切换并设为下次启动默认路径");
    } catch (error) {
      if (switchId === switchRequestIdRef.current) {
        setConfigMessage(`切换配置失败：${String(error)}`);
        switchingConfigRef.current = false;
        onSwitchError();
      }
    } finally {
      if (switchId === switchRequestIdRef.current) {
        switchingConfigRef.current = false;
        setSwitchingConfig(false);
      }
    }
  };

  const handleHostsImported = async () => {
    const latest = await loadData();
    if (
      latest &&
      latest.path === settingsBaseRef.current.path &&
      settingsSnapshotRef.current !== null &&
      JSON.stringify(settingsFromSnapshot(latest.config.settings)) ===
        JSON.stringify(settingsSnapshotRef.current)
    ) {
      settingsBaseRef.current = { path: latest.path, generation: latest.configGeneration };
    }
  };

  return {
    settingsForm,
    configPath,
    setConfigPath: (path: string) => {
      configRequestId.current += 1;
      setConfigPath(path);
      setConfigMessage("");
    },
    configMessage,
    configBusy: validatingConfig || switchingConfig,
    switchingConfig,
    openSettings,
    syncFromSnapshot,
    updateSettings,
    cancelPendingValidation,
    saveSettings,
    validateConfigPath,
    switchConfigPath,
    handleHostsImported,
  };
}
