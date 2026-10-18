import type { Dispatch, SetStateAction } from "react";
import type { Tunnel, TunnelGroup } from "../types";

type Props = {
  tunnels: Tunnel[];
  groups: TunnelGroup[];
  selectedIds: string[];
  setSelectedIds: Dispatch<SetStateAction<string[]>>;
  busy: boolean;
  cancelRequested: boolean;
  progress: { done: number; total: number };
  retry: { command: "start_tunnel" | "stop_tunnel"; items: Tunnel[] } | null;
  result: string;
  run: (command: "start_tunnel" | "stop_tunnel", items: Tunnel[]) => Promise<void>;
  requestCancel: () => void;
};

export function BatchToolbar(props: Props) {
  const selected = props.tunnels.filter((tunnel) => props.selectedIds.includes(tunnel.id));
  return <div className="batch-toolbar" aria-label="批量操作">
    <label className="batch-select-all"><input type="checkbox" aria-label="全选" disabled={props.busy || !props.tunnels.length}
      checked={!!props.tunnels.length && selected.length === props.tunnels.length}
      ref={(node) => { if (node) node.indeterminate = selected.length > 0 && selected.length < props.tunnels.length; }}
      onChange={(event) => props.setSelectedIds(event.target.checked ? props.tunnels.map((item) => item.id) : [])} /> 全选</label>
    <select aria-label="按服务器选择" value="" disabled={props.busy}
      onChange={(event) => props.setSelectedIds(props.groups.find((group) => group.key === event.target.value)?.tunnels.map((item) => item.id) ?? [])}>
      <option value="" disabled>按服务器选择</option>
      {props.groups.map((group) => <option key={group.key} value={group.key}>{group.name}</option>)}
    </select>
    <span className="batch-count">已选 {selected.length} / {props.tunnels.length}</span>
    <button className="primary batch-action" disabled={props.busy || !selected.length}
      onClick={() => void props.run("start_tunnel", selected)}>批量启动</button>
    <button className="batch-action" disabled={props.busy || !selected.length}
      onClick={() => void props.run("stop_tunnel", selected)}>批量停止</button>
    <button className="batch-action" disabled={props.busy || !selected.length} onClick={() => props.setSelectedIds([])}>清空选择</button>
    {props.busy && <button className="batch-action batch-cancel" disabled={props.cancelRequested} onClick={props.requestCancel}>
      {props.cancelRequested ? "等待当前操作结束" : "取消剩余任务"}
    </button>}
    {props.retry && <button className="batch-action batch-retry" disabled={props.busy}
      onClick={() => void props.run(props.retry!.command, props.retry!.items)}>
      重试失败项（{props.retry.items.length}）
    </button>}
    {props.progress.total > 0 && <span className="batch-progress">已处理 {props.progress.done}/{props.progress.total}</span>}
    {props.busy && <span className="batch-hint">取消仅跳过剩余条目，不中断当前操作。</span>}
    {props.result && <div className="batch-result" role="status">{props.result}</div>}
  </div>;
}
