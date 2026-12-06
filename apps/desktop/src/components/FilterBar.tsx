import { useEffect, useRef } from "react";
import type { Status, Tunnel } from "../types";
import { matchesStatusFilter, type StatusFilter } from "../tunnelUsage";

type Props = {
  tunnels: Tunnel[];
  statuses: Record<string, Status>;
  query: string;
  setQuery: (value: string) => void;
  statusFilter: StatusFilter;
  setStatusFilter: (value: StatusFilter) => void;
};

const filters: Array<{ key: StatusFilter; label: string }> = [
  { key: "all", label: "全部" },
  { key: "running", label: "运行中" },
  { key: "stopped", label: "已停止" },
  { key: "error", label: "异常" },
];

export function FilterBar({ tunnels, statuses, query, setQuery, statusFilter, setStatusFilter }: Props) {
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        inputRef.current?.focus();
        inputRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  if (!tunnels.length) return null;

  return <div className="filter-bar" role="search" aria-label="筛选转发">
    <div className="filter-search">
      <input
        ref={inputRef}
        type="search"
        aria-label="搜索转发"
        placeholder="搜索名称、端口或服务器... (Ctrl+K)"
        value={query}
        onChange={(event) => setQuery(event.target.value)}
      />
      {query && <button type="button" className="filter-clear-btn" aria-label="清空搜索"
        onClick={() => setQuery("")}>×</button>}
    </div>
    <div className="filter-pills" role="group" aria-label="按状态筛选">
      {filters.map((item) => {
        const count = item.key === "all"
          ? tunnels.length
          : tunnels.filter((tunnel) => matchesStatusFilter(statuses[tunnel.name], item.key)).length;
        return <button
          key={item.key}
          type="button"
          className={`filter-pill ${statusFilter === item.key ? "active" : ""}`}
          aria-pressed={statusFilter === item.key}
          onClick={() => setStatusFilter(item.key)}
        >
          {item.label} <span className="filter-pill-count">{count}</span>
        </button>;
      })}
    </div>
  </div>;
}

