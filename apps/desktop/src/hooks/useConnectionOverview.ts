import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { nextMonitor, type Monitor, type OverviewSample } from "../connectionMetrics";

export function useConnectionOverview(epoch?: number) {
  const [monitor, setMonitor] = useState<Monitor | null>(null);
  const [error, setError] = useState("");
  const [paused, setPaused] = useState(false);
  const [busy, setBusy] = useState(false);
  const active = useRef<number | null>(null);
  const interrupted = useRef(false);
  const revision = useRef(0);

  const refresh = useCallback(async () => {
    if (active.current === revision.current || document.visibilityState === "hidden") return;
    const request = revision.current;
    active.current = request;
    setBusy(true);
    try {
      const next = await invoke<OverviewSample>("get_connection_overview");
      if (request !== revision.current) return;
      if (epoch !== undefined && next.configEpoch !== epoch) {
        interrupted.current = true;
        setError("配置已切换，等待同步");
        return;
      }
      const gap = interrupted.current;
      interrupted.current = false;
      setMonitor((last) => nextMonitor(last, next, gap));
      setError("");
    } catch (e) {
      if (request === revision.current) {
        interrupted.current = true;
        setError(String(e));
      }
    } finally {
      if (active.current === request) active.current = null;
      if (request === revision.current) setBusy(false);
    }
  }, [epoch]);

  useEffect(() => {
    setMonitor(null);
    setError("");
    setPaused(false);
  }, [epoch]);

  useEffect(() => {
    setBusy(false);
    const visible = () => {
      if (document.visibilityState === "hidden") {
        revision.current++;
        interrupted.current = true;
        setBusy(false);
      } else if (!paused) void refresh();
    };
    visible();
    const poll = paused ? undefined : window.setInterval(visible, 1500);
    document.addEventListener("visibilitychange", visible);
    return () => {
      revision.current++;
      interrupted.current = true;
      window.clearInterval(poll);
      document.removeEventListener("visibilitychange", visible);
    };
  }, [paused, refresh]);

  return { monitor, error, paused, setPaused, busy, refresh };
}
