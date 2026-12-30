export type Target = {
  id: string;
  expectedPath: string;
  expectedGeneration: number;
  epoch?: number;
  name: string;
  address: string;
  jump?: string;
};

export type Side = "local" | "remote";
export type Entry = {
  name: string;
  kind: "file" | "folder" | "link" | "other";
  size: number | null;
  modified: number | null;
  stamp?: string;
};
export type Listing = {
  path: string;
  parent: string | null;
  roots: string[];
  entries: Entry[];
};
export type Progress = {
  id: string;
  scanning: boolean;
  phase?: "scanning" | "copying" | "verifying" | "publishing" | "finalizing" | "checking";
  temporary?: string | null;
  bytes: number;
  total: number;
  items: number;
  finished: number;
};
export type Status = { connected: boolean; progress: Progress | null };
export type Request = Entry & {
  id: string;
  upload: boolean;
  localDir: string;
  remoteDir: string;
};
export type Task = {
  request: Request;
  state: "queued" | "running" | "cancelled" | "done" | "error" | "paused" | "uncertain";
  receipt?: string;
  missing?: boolean;
  changed?: boolean;
  checked?: boolean;
  refreshing?: boolean;
  temporary?: string;
  temporaryAfter?: number;
  started?: number;
  progress?: Progress;
  rate?: number;
  error?: string;
  cancelling?: boolean;
};
export type Drag = {
  side: Side;
  entries: Entry[];
  localDir: string;
  remoteDir: string;
  sessionId: string;
};

export function selectors(target: Target) {
  const { id, expectedPath, expectedGeneration } = target;
  return { id, expectedPath, expectedGeneration };
}

export function sizeLabel(bytes: number | null) {
  if (bytes === null || bytes < 0 || !Number.isFinite(bytes)) return "—";
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${Number(value.toFixed(value >= 100 || !index ? 0 : 1))} ${units[index]}`;
}

const pad = (n: number) => String(n).padStart(2, "0");

export function dateLabel(seconds: number | null) {
  if (seconds === null) return "—";
  const date = new Date(seconds * 1000);
  const year = date.getFullYear() === new Date().getFullYear() ? "" : date.getFullYear() + "-";
  return year + pad(date.getMonth() + 1) + "-" + pad(date.getDate())
    + " " + pad(date.getHours()) + ":" + pad(date.getMinutes());
}

export function join(dir: string, name: string, remote: boolean) {
  const separator = remote || dir.startsWith("/") ? "/" : "\\";
  return dir + (dir.endsWith(separator) ? "" : separator) + name;
}

export const regular = (entry: Entry) => entry.kind === "file" || entry.kind === "folder";
export const pending = (task: Task) => task.state === "queued" || task.state === "running";
export const committing = (task: Task) => task.state === "running"
  && (task.progress?.phase === "publishing" || task.progress?.phase === "finalizing");
export const destination = (request: Request) => request.upload ? request.remoteDir : request.localDir;
export const targetPath = (request: Request, name = request.name) =>
  join(destination(request), name, request.upload);

const collator = new Intl.Collator("zh-CN", { numeric: true, sensitivity: "base" });
export type Sort = "name" | "size" | "modified";
export function visible(entries: Entry[], search: string, showHidden: boolean, sort: Sort, desc: boolean) {
  const query = search.toLocaleLowerCase();
  return entries.filter((entry) => (showHidden || !entry.name.startsWith("."))
    && entry.name.toLocaleLowerCase().includes(query)).sort((a, b) => {
    const folder = Number(b.kind === "folder") - Number(a.kind === "folder");
    if (folder) return folder;
    const value = sort === "name" ? 0 : (a[sort] ?? -1) - (b[sort] ?? -1);
    return (value || collator.compare(a.name, b.name)) * (desc ? -1 : 1);
  });
}

export function requestId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  return Array.from(bytes, (v) => v.toString(16).padStart(2, "0")).join("")
    .replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/, "$1-$2-$3-$4-$5");
}
