import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Tunnel } from "../types";

export function useDiagnostics(
  markTunnelsUsed: (ids: string[]) => void,
  onNotice: (message: string) => void,
) {
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [diagnostics, setDiagnostics] = useState<{ tunnel: string; text: string } | null>(null);
  const [loadingDiagnostics, setLoadingDiagnostics] = useState(false);
  const diagnosticsRequestId = useRef(0);

  const openDiagnosticsModal = async (tunnelName: string, loader: () => Promise<string>) => {
    const requestId = ++diagnosticsRequestId.current;
    setLoadingDiagnostics(true);
    setDiagnostics({ tunnel: tunnelName, text: "" });
    try {
      const result = await loader();
      if (requestId === diagnosticsRequestId.current) {
        setDiagnostics({
          tunnel: tunnelName,
          text: typeof result === "string" ? result : JSON.stringify(result, null, 2),
        });
      }
    } catch (error) {
      if (requestId === diagnosticsRequestId.current) {
        setDiagnostics({ tunnel: tunnelName, text: String(error) });
      }
    } finally {
      if (requestId === diagnosticsRequestId.current) {
        setLoadingDiagnostics(false);
      }
    }
  };

  const showDiagnostics = (name: string, id?: string, instanceId?: number, expectedGeneration?: number) =>
    openDiagnosticsModal(name, () => invoke<string>("get_tunnel_diagnostics", {
      name,
      ...(id ? { id } : {}),
      ...(instanceId !== undefined ? { instanceId } : {}),
      ...(expectedGeneration !== undefined ? { expectedGeneration } : {}),
    }));

  const checkTunnelHealth = (tunnel: Tunnel, instanceId?: number) =>
    openDiagnosticsModal(tunnel.name, () =>
      invoke<string>("check_tunnel_health", {
        name: tunnel.name,
        id: tunnel.id,
        ...(instanceId !== undefined ? { instanceId } : {}),
        probeHttp: false,
      }));

  const closeDiagnostics = () => {
    diagnosticsRequestId.current += 1;
    setLoadingDiagnostics(false);
    setDiagnostics(null);
  };

  const copy = async (text: string, id: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedId(id);
      setTimeout(() => setCopiedId(null), 2000);
      const match = /^(?:card|tbl)-(?:local|remote|dynamic)-(.+)$/.exec(id);
      if (match) markTunnelsUsed([match[1]]);
    } catch (error) {
      onNotice(`复制失败：${String(error)}`);
    }
  };

  return {
    copiedId,
    diagnostics,
    loadingDiagnostics,
    showDiagnostics,
    checkTunnelHealth,
    closeDiagnostics,
    copy,
  };
}
