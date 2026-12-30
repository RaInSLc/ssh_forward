import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { selectors, type Listing, type Side, type Target } from "./model";

type Phase = "connecting" | "restricted" | "online" | "offline" | "failed";
type View = {
  listing?: Listing;
  error?: string;
  failedPath?: string;
  loading: boolean;
  unverified?: boolean;
  listedAt?: number;
};

function directoryFailure(error: unknown): string | undefined {
  if (typeof error === "object" && error && "directory" in error && typeof error.directory === "string") {
    return error.directory;
  }
}

// Compare failed requests to the displayed directory without changing the path
// sent to the backend. Never collapse ".." across a possible link or mount.
function sameDirectory(requested: string, displayed: string, remote: boolean) {
  const windows = !remote && (/^[a-z]:[\\/]/i.test(displayed) || displayed.startsWith("\\\\"));
  function key(path: string) {
    const value = windows ? path.replaceAll("\\", "/").toLowerCase() : path;
    const prefix = value.match(windows ? /^(?:[a-z]:\/|\/\/)/ : /^\//)?.[0] ?? "";
    const parts = value.slice(prefix.length).split("/").filter((part) => part && part !== ".");
    return prefix + parts.join("/");
  }
  return key(requested) === key(displayed);
}

function useDirectory(remote: boolean) {
  const [view, set] = useState<View>({ loading: true });
  const [draft, setDraft] = useState<string | null>(null);
  const serial = useRef(0);
  const reading = useRef(false);
  const path = useRef<string | undefined>(undefined);
  // Until a request succeeds or the old directory is explicitly accepted, retry
  // the requested location. Undefined is a real request for the home directory.
  const requested = useRef<string | undefined>(undefined);
  const detached = useRef(false);
  const home = useRef<string | undefined>(undefined);

  const reset = useCallback((loading: boolean, clear: boolean) => {
    // A local, read-only refresh can finish after disconnect. Reconnecting
    // always supersedes it, just like navigating to a different directory.
    if (!loading && !clear && detached.current) return;
    ++serial.current;
    reading.current = false;
    detached.current = false;
    setDraft(null);
    if (clear) {
      home.current = undefined;
      path.current = undefined;
      requested.current = undefined;
    }
    set((v) => clear ? { loading } : { ...v, loading, unverified: loading || v.unverified });
  }, []);

  const load = useCallback(async (sessionId: string | null, next?: string, connect = false) => {
    if (!sessionId && (remote || connect || !next)) return;
    const operation = ++serial.current;
    reading.current = true;
    detached.current = sessionId === null;
    setDraft(null);
    set((v) => ({ ...v, loading: true }));
    try {
      const listing = connect ? await invoke<Listing>("sftp_connect", { sessionId })
        : await invoke<Listing>("sftp_list", { sessionId, remote, path: next ?? null });
      if (operation !== serial.current) return;
      path.current = listing.path;
      requested.current = listing.path;
      if (next === undefined) home.current = listing.path;
      set({ listing, loading: false, listedAt: operation });
      return listing;
    } catch (error) {
      if (operation !== serial.current) return;
      requested.current = next;
      const failure = directoryFailure(error);
      const attempted = next ?? home.current;
      set((v) => ({
        ...v, loading: false, error: failure ?? String(error),
        failedPath: next ?? "主目录",
        // A second failed navigation cannot make a stale listing usable again.
        unverified: v.unverified || !attempted || !v.listing || sameDirectory(attempted, v.listing.path, remote),
      }));
      if (connect && !failure) throw error;
    } finally {
      if (operation === serial.current) {
        detached.current = false;
        reading.current = false;
      }
    }
  }, [remote]);

  // A filesystem call may outlive the queue. Invalidate just this read so a
  // late result cannot replace a newer listing or release a post-cancel lock.
  function stopRead(operation: number) {
    if (serial.current !== operation || !reading.current) return;
    ++serial.current;
    detached.current = false;
    reading.current = false;
    set((v) => ({ ...v, loading: false, unverified: true, failedPath: v.listing?.path,
      error: "已停止等待目录刷新" }));
  }

  const refresh = useCallback((sessionId: string | null) =>
    load(sessionId, requested.current), [load]);

  const mkdir = async (sessionId: string, name: string) => {
    const current = path.current;
    if (!current || view.loading) return;
    const operation = ++serial.current;
    reading.current = true;
    set((v) => ({ listing: v.listing, loading: true }));
    try {
      await invoke("sftp_mkdir", { sessionId, remote, path: current, name });
      if (serial.current === operation) await load(sessionId, current);
    } catch (error) {
      if (serial.current === operation) {
        reading.current = false;
        set((v) => ({ ...v, loading: false, error: String(error) }));
      }
    }
  };

  function keepDirectory() {
    if (view.listing && !view.loading && !view.unverified && view.failedPath) {
      requested.current = view.listing.path;
      setDraft(null);
      set({ loading: false, listing: view.listing, listedAt: view.listedAt });
    }
  }

  return { ...view, reset, load, refresh, mkdir, path, serial, reading, stopRead, draft, setDraft, keepDirectory };
}

export type Directory = ReturnType<typeof useDirectory>;

async function closeSession(sessionId: string) {
  await invoke("sftp_close", { sessionId }).catch(() => undefined);
}

export function useFiles(target: Target, stale: boolean, paused = false) {
  const local = useDirectory(false);
  const remote = useDirectory(true);
  const [status, setPhase] = useState<Phase>("connecting");
  const phase = status === "restricted" && remote.listing ? "online" : status;
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(1);
  const [sessionId, setSessionId] = useState("");
  const active = useRef("");
  const original = useRef("");
  const [rejected, setRejected] = useState(false);
  const lastClosed = useRef("");

  const disconnect = useCallback((message = "") => {
    setPhase(message ? "failed" : "offline");
    setError(message);
    setSessionId("");
    local.reset(false, false);
    remote.reset(false, true);
    const id = active.current;
    active.current = "";
    if (id) {
      lastClosed.current = id;
      void closeSession(id);
    }
  }, [local.reset, remote.reset]);

  useEffect(() => {
    if (stale || rejected || paused) {
      disconnect();
      return;
    }
    let disposed = false;
    const connect = async () => {
      // Defer until after React's mount probe. An old response may only close its own token.
      await Promise.resolve();
      if (disposed) return;
      lastClosed.current = "";
      setPhase("connecting");
      setError("");
      remote.reset(true, true);
      local.reset(true, false);
      let id = "";
      try {
        id = await invoke<string>("sftp_begin", {
          ...selectors(target),
          ...(target.epoch !== undefined && { expectedEpoch: target.epoch }),
          ...(original.current && { expectedSession: original.current }),
        });
        if (disposed) {
          await closeSession(id);
          return;
        }
        // Bind all retries to this page's first session, including failed reconnects.
        original.current ||= id;
        active.current = id;
        setSessionId(id);
        void local.refresh(id);
        const listing = await remote.load(id, undefined, true);
        if (!disposed && active.current === id) setPhase(listing ? "online" : "restricted");
      } catch (reason) {
        if (!disposed && active.current === id) {
          if (reason && typeof reason === "object" && "stale" in reason && reason.stale === true) {
            setRejected(true);
            return;
          }
          setPhase("failed");
          setError(String(reason));
          if (!id) local.reset(false, false);
        }
      }
    };
    void connect();
    return () => {
      disposed = true;
      const id = active.current;
      active.current = "";
      if (id) void closeSession(id);
    };
  }, [attempt, target, stale, rejected, paused, disconnect, local.refresh, local.reset, remote.load, remote.reset]);

  function refreshDestination(side: Side, path: string, id: string) {
    const dir = side === "remote" ? remote : local;
    // A later file in a batch can close the SSH session before earlier
    // completed downloads have been reflected in the local listing.
    const offlineLocal = side === "local" && !active.current && lastClosed.current === id && !stale;
    if (!id || stale || rejected) return true;
    if (side === "remote" && active.current !== id) {
      // The next authorized connection always loads a fresh directory. Wait
      // for it, but never list the old path with a new session's token.
      return phase === "online" && !!active.current;
    }
    if (active.current !== id && !offlineLocal) return true;
    if (dir.loading || dir.draft !== null || dir.failedPath) return false;
    if (dir.path.current !== path) return true;
    void dir.load(side === "local" ? null : id, path);
    return true;
  }

  return {
    local, remote, sessionId, phase, error, rejected, disconnect, refreshDestination,
    reconnect: () => {
      disconnect();
      setAttempt((current) => current + 1);
    },
  };
}
