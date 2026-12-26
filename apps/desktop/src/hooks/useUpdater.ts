import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";

export function useUpdater(appVersion: string) {
  const [updateAvailable, setUpdateAvailable] = useState<Update | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<number | null>(null);
  const [updateDownloaded, setUpdateDownloaded] = useState(false);
  const [updateMessage, setUpdateMessage] = useState("");

  useEffect(() => {
    const timer = window.setTimeout(() => {
      void Promise.resolve(check())
        .then((update) => {
          if (update?.available) {
            setUpdateAvailable(update);
            setUpdateMessage(`发现新版本 v${update.version}`);
          }
        })
        .catch(() => { /* 静默检查失败不打扰用户 */ });
    }, 5000);
    return () => window.clearTimeout(timer);
  }, []);

  const checkForUpdates = async () => {
    try {
      setCheckingUpdate(true);
      setUpdateMessage("正在检查更新...");
      const update = await check();
      if (update?.available) {
        setUpdateAvailable(update);
        setUpdateMessage(`发现新版本 v${update.version}`);
      } else {
        setUpdateAvailable(null);
        setUpdateMessage(`当前已是最新版本 (v${appVersion})`);
      }
    } catch (error) {
      setUpdateMessage(`检查更新提示: ${String(error)}`);
    } finally {
      setCheckingUpdate(false);
    }
  };

  const installUpdate = async () => {
    if (!updateAvailable) return;
    try {
      setUpdateProgress(0);
      let downloaded = 0;
      let length = 0;
      await updateAvailable.downloadAndInstall((event) => {
        if (event.event === "Started") length = event.data.contentLength ?? 0;
        if (event.event === "Progress") {
          downloaded += event.data.chunkLength;
          if (length) setUpdateProgress(Math.round((downloaded / length) * 100));
        }
        if (event.event === "Finished") setUpdateProgress(100);
      });
      setUpdateDownloaded(true);
      setUpdateMessage("更新已安装完成，点击下方按钮立即重启生效。");
    } catch (error) {
      setUpdateMessage(`更新失败: ${String(error)}`);
      setUpdateProgress(null);
    }
  };

  const restartApp = async () => {
    try {
      setUpdateMessage("正在重启应用...");
      await invoke("restart_app");
    } catch (error) {
      setUpdateMessage(`重启失败: ${String(error)}`);
    }
  };

  return {
    updateAvailable,
    checkingUpdate,
    updateProgress,
    updateDownloaded,
    updateMessage,
    checkForUpdates,
    installUpdate,
    restartApp,
  };
}
