import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { DragEvent, KeyboardEvent, MouseEvent, ReactNode } from "react";
import { EntryIcon, Icon, type IconName } from "./Icons";
import { dateLabel, join, regular, sizeLabel, visible, type Entry, type Side, type Sort } from "./model";
import type { Directory } from "./useFiles";

type Props = {
  side: Side;
  title: string;
  dir: Directory;
  sessionId: string;
  ready: boolean;
  showHidden: boolean;
  blocked: boolean;
  dropping: boolean;
  fallback?: ReactNode;
  send: (entries: Entry[]) => void;
  start: (e: DragEvent, entries: Entry[]) => void;
  end: () => void;
  over: (e: DragEvent) => void;
  drop: (e: DragEvent) => void;
  leave: () => void;
};

const rowHeight = 34;
const empty: Entry[] = [];

function sameVersion(entry: Entry, saved?: Entry | null) {
  return !!saved && entry.name === saved.name && entry.kind === saved.kind && entry.size === saved.size
    && entry.modified === saved.modified && entry.stamp === saved.stamp;
}

function snapshot(entries: Entry[]) {
  return new Map(entries.map((entry) => [entry.name, { ...entry }]));
}

export function FilePane({ side, title, dir, sessionId, ready, showHidden, blocked, dropping,
  fallback, send, start, end, over, drop, leave }: Props) {
  const remote = side === "remote";
  const label = remote ? "远程" : "本地";
  const action = remote ? "下载" : "上传";
  const { listing, loading, error } = dir;
  const path = listing?.path ?? "";
  const input = dir.draft ?? path;
  // After a failed refresh followed by a failed navigation, Refresh retries
  // the latter. The path field must still be able to re-read the former.
  const canOpen = !!input && (!dir.failedPath || dir.draft !== null || !!dir.unverified);
  const [creating, setCreating] = useState(false);
  const [folder, setFolder] = useState("");
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<Sort>("name");
  const [desc, setDesc] = useState(false);
  const [selected, setSelected] = useState(() => snapshot([]));
  const [selectionNote, setSelectionNote] = useState("");
  const source = useRef({ sessionId, path, query, showHidden, listing });
  const dragging = useRef(false);
  const [scroll, setScroll] = useState(0);
  const [height, setHeight] = useState(560);
  const viewport = useRef<HTMLDivElement>(null);
  const address = useRef<HTMLInputElement>(null);
  const anchor = useRef<Entry | null>(null);
  const rows = useMemo(() => visible(listing?.entries ?? empty, query, showHidden, sort, desc),
    [listing, query, showHidden, sort, desc]);
  const available = useMemo(() => rows.filter(regular), [rows]);
  const picked = useMemo(() => available.filter((e) => sameVersion(e, selected.get(e.name))), [available, selected]);
  const disabled = loading || !sessionId || !listing || blocked || dir.draft !== null;
  const hiddenCount = listing && !showHidden && !query ? listing.entries.length - rows.length : 0;
  const includesFolders = picked.some((entry) => entry.kind === "folder");
  const offlineRefresh = !remote && !!listing && (!dir.failedPath || dir.failedPath === path);
  const canRefresh = !loading && !blocked && dir.draft === null && (!!sessionId || offlineRefresh);
  const first = Math.max(0, Math.floor(scroll / rowHeight) - 6);
  const last = first + Math.ceil(height / rowHeight) + 14;

  useEffect(() => {
    if (!viewport.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => setHeight(entry.contentRect.height));
    observer.observe(viewport.current);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    setQuery("");
    setSearching(false);
    setCreating(false);
  }, [path]);

  // Reconcile before paint so a refresh cannot leave an old drag payload
  // usable for even one frame. Moving the other pane is allowed in this session.
  useLayoutEffect(() => {
    const old = source.current;
    source.current = { sessionId, path, query, showHidden, listing };
    const switched = sessionId !== old.sessionId;
    const reset = switched || path !== old.path || query !== old.query || showHidden !== old.showHidden;
    if (!reset && old.listing === listing) return;
    if (reset || (anchor.current && !available.some((e) => sameVersion(e, anchor.current)))) {
      anchor.current = null;
    }
    if (!reset && picked.length === selected.size) return;
    if (dragging.current) {
      dragging.current = false;
      end();
    }
    if (selected.size) setSelected(snapshot(reset ? [] : picked));
    if (!reset) {
      setSelectionNote((selected.size - picked.length) + " 项已变化或移除，已取消相应勾选。请核对后重新选择。");
    } else if (switched && selected.size) {
      setSelectionNote("会话已变更，已清空勾选。请核对接收目录后重新选择。");
    } else if (old.path && old.sessionId) {
      setSelectionNote("");
    }
  }, [sessionId, path, query, showHidden, listing, available, picked, selected, end]);

  useEffect(() => {
    if (viewport.current) viewport.current.scrollTop = 0;
    setScroll(0);
  }, [path, sort, desc, query, showHidden]);

  function go(next?: string) {
    if (loading || !sessionId || blocked) return;
    setSearching(false);
    setQuery("");
    setCreating(false);
    void dir.load(sessionId, next);
  }

  function toggleSearch() {
    setSearching(!searching);
    setQuery("");
    setCreating(false);
  }

  function open(entry: Entry) {
    if (entry.kind === "folder") go(join(path, entry.name, remote));
  }

  function select(entry: Entry, event: MouseEvent | KeyboardEvent, toggle = false) {
    if (disabled || !regular(entry)) return;
    const name = entry.name;
    const multi = event.ctrlKey || event.metaKey || toggle;
    const next = new Map(multi ? selected : undefined);
    const from = available.findIndex((item) => sameVersion(item, anchor.current));
    if (event.shiftKey && from >= 0) {
      const to = available.indexOf(entry);
      for (const item of available.slice(Math.min(from, to), Math.max(from, to) + 1)) {
        next.set(item.name, { ...item });
      }
    } else {
      if (next.has(name)) next.delete(name);
      else next.set(name, { ...entry });
      anchor.current = { ...entry };
    }
    setSelected(next);
    setSelectionNote("");
  }

  function all(on: boolean) {
    if (on && disabled) return;
    setSelected(snapshot(on ? available : []));
    setSelectionNote("");
    anchor.current = null;
  }

  function keydown(e: KeyboardEvent) {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement) return;
    const ctrl = e.ctrlKey || e.metaKey;
    if (ctrl && e.key.toLowerCase() === "a") {
      e.preventDefault();
      all(true);
    } else if (ctrl && e.key.toLowerCase() === "l") {
      e.preventDefault();
      address.current?.select();
    } else if (ctrl && e.key.toLowerCase() === "f") {
      e.preventDefault();
      setSearching(true);
      setCreating(false);
    } else if (e.key === "Escape") {
      all(false);
      setSearching(false);
      setQuery("");
    } else if (e.key === "Backspace" && listing?.parent && !disabled) {
      e.preventDefault();
      go(listing.parent);
    }
  }

  function tool(icon: IconName, title: string, click: () => void, off = disabled, active = false, hint = title) {
    return <button type="button" className={"fm-tool" + (active ? " active" : "")}
      aria-label={label + title} title={hint} disabled={off} onClick={click}>
      <Icon name={icon} />
    </button>;
  }

  function column(key: Sort, title: string) {
    return <button type="button" className={"fm-col-" + key} onClick={() => {
      setDesc(sort === key ? !desc : key !== "name");
      setSort(key);
    }}>{title}{sort === key && <Icon name={desc ? "down" : "up"} size={12} />}</button>;
  }

  return <section className={"fm-pane " + side + (dropping ? " fm-dropping" : "")}
    aria-label={label + "文件"} onKeyDown={keydown} onDragOver={over} onDragEnter={over}
    onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) leave(); }}
    onDrop={drop}>
    <div className="fm-toolbar">
      <div className="fm-pane-icon"><Icon name={remote ? "server" : "monitor"} size={18} /></div>
      <strong>{label}</strong>
      <span className="fm-truncate fm-host" title={title}>{title}</span>
      <div className="fm-tools">
        {tool("home", "主目录", () => go(), loading || !sessionId || blocked)}
        {tool("up", "上一级", () => go(listing?.parent ?? undefined), disabled || !listing?.parent)}
        {tool("refresh", "刷新", () => { void dir.refresh(sessionId || null); }, !canRefresh, false,
          dir.failedPath ? "重试打开「" + dir.failedPath + "」" : "刷新")}
        {tool("new", "新建文件夹", () => {
          setCreating(!creating);
          setFolder("");
          setSearching(false);
          setQuery("");
        }, disabled || !!dir.failedPath || !ready, creating)}
        {tool("search", "搜索", toggleSearch, disabled, searching)}
      </div>
    </div>
    <form className="fm-path" onSubmit={(event) => {
      event.preventDefault();
      if (canOpen) go(input);
    }}>
      {!remote && listing && listing.roots.length > 0 && <select aria-label="切换本地磁盘" value=""
        disabled={disabled} onChange={(e) => go(e.target.value)}>
        <option value="" disabled>磁盘</option>
        {listing.roots.map((root) => <option key={root} value={root}>{root}</option>)}
      </select>}
      <div className="fm-path-field">
        <Icon name="folder" size={15}/>
        <input ref={address} value={input} aria-label={label + "路径"} spellCheck={false}
          title={path} placeholder={remote ? "远程路径" : "本地路径"}
          disabled={loading || !sessionId || blocked}
          onChange={(e) => dir.setDraft(e.target.value === path ? null : e.target.value)}
          onFocus={(e) => e.currentTarget.select()}
          onKeyDown={(e) => { if (e.key === "Escape") { dir.setDraft(null); e.currentTarget.blur(); } }} />
        <button aria-label={"前往" + label + "目录"} title="前往目录" disabled={loading || !canOpen || blocked || !sessionId}>
          <Icon name="right" size={15} />
        </button>
      </div>
    </form>
    {searching && <div className="fm-inline">
      <Icon name="search" size={15} />
      <input autoFocus aria-label={"搜索" + label} value={query} placeholder="筛选当前目录"
        onChange={(e) => setQuery(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Escape") toggleSearch(); }} />
      {tool("close", "关闭搜索", toggleSearch, false)}
    </div>}
    {creating && <form className="fm-inline" onSubmit={(e) => {
      e.preventDefault();
      if (folder.trim() && ready && !disabled && !dir.failedPath) {
        setCreating(false);
        void dir.mkdir(sessionId, folder);
      }
    }}>
      <Icon name="new" />
      <input autoFocus aria-label={label + "新文件夹名称"} placeholder="输入文件夹名称" value={folder}
        onChange={(e) => setFolder(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape") setCreating(false); }} />
      <button className="fm-create" disabled={disabled || !ready || !folder.trim()}>创建</button>
      {tool("close", "取消新建", () => setCreating(false), false)}
    </form>}
    {error && !fallback && <div role="alert" className="fm-dir-error">
      <Icon name="alert" />
      <span>{dir.failedPath ? "未打开「" + dir.failedPath + "」。" : ""}{error}
        {dir.failedPath && listing && dir.unverified && "。请重新读取目录后再传输。"}
      </span>
      {dir.failedPath && listing && !dir.unverified && <button type="button" onClick={dir.keepDirectory}
        disabled={loading} title={"仍使用「" + path + "」"}>仍使用原目录</button>}
    </div>}
    {selectionNote && <div className="fm-notice" role="status">
      <Icon name="alert" />
      <span>{selectionNote}</span>
      <button type="button" aria-label={"关闭" + label + "勾选提示"} onClick={() => setSelectionNote("")}>
        <Icon name="close" />
      </button>
    </div>}
    <div className="fm-grid fm-columns">
      <input type="checkbox" aria-label={"全选" + label} disabled={disabled || !available.length}
        ref={(el) => { if (el) el.indeterminate = picked.length > 0 && picked.length < available.length; }}
        checked={!!available.length && picked.length === available.length}
        onChange={(e) => all(e.target.checked)} />
      {column("name", "名称")}{column("size", "大小")}{column("modified", "修改时间")}
    </div>
    <div className="fm-viewport" role="listbox" aria-multiselectable aria-label={label + "目录"}
      aria-busy={loading} ref={viewport} onScroll={(e) => setScroll(e.currentTarget.scrollTop)}
      onClick={(e) => { if (e.currentTarget === e.target) all(false); }}>
      {fallback ?? (loading && !listing ? <div className="fm-empty"><i className="fm-spinner" />正在读取目录…</div>
        : !rows.length ? <div className="fm-empty"><Icon name="folder" size={33} />
          {query ? "没有匹配的项目" : !listing ? "请输入可访问的绝对路径"
            : hiddenCount ? "有 " + hiddenCount + " 个隐藏项目" : "此目录为空"}
          {hiddenCount > 0
            ? <small>点击顶部「隐藏项」查看。传输整个文件夹时会包含隐藏项。</small>
            : listing && !query && ready && <small>将{remote ? "本地" : "远程"}文件拖到这里{remote ? "上传" : "下载"}</small>}
        </div> : <div className="fm-entries" style={{ height: rows.length * rowHeight }}>
          {rows.slice(first, last).map((entry, index) => {
            const checked = sameVersion(entry, selected.get(entry.name));
            const usable = regular(entry);
            const hint = entry.kind === "folder" ? entry.name + " · 传输文件夹时包含隐藏项"
              : usable ? entry.name : entry.name + " · 暂不支持传输链接或特殊文件";
            return <div key={entry.name} role="option" aria-selected={checked} aria-label={entry.name}
              aria-disabled={!usable} tabIndex={usable ? 0 : -1} title={hint}
              className={"fm-grid fm-entry" + (checked ? " selected" : "")}
              style={{ top: (first + index) * rowHeight, height: rowHeight }}
              draggable={ready && usable} onDragStart={(e) => {
                if (!ready || !usable) { e.preventDefault(); return; }
                const items = checked ? picked : [entry];
                if (!checked) {
                  setSelected(snapshot(items));
                  setSelectionNote("");
                  anchor.current = { ...entry };
                }
                dragging.current = true;
                start(e, items);
              }} onDragEnd={() => { dragging.current = false; end(); }} onClick={(e) => select(entry, e)}
              onDoubleClick={() => open(entry)} onKeyDown={(e) => {
                if (e.key === "Enter") open(entry);
                if (e.key === " ") { e.preventDefault(); select(entry, e, true); }
              }}>
              <input type="checkbox" checked={checked} aria-label={"选择 " + entry.name} tabIndex={-1}
                disabled={disabled || !usable} readOnly onDoubleClick={(e) => e.stopPropagation()}
                onClick={(e) => { e.stopPropagation(); select(entry, e, true); }} />
              <span className="fm-name"><EntryIcon name={entry.name} kind={entry.kind} />
                <bdi className="fm-truncate">{entry.name}</bdi></span>
              <span className="fm-size">{entry.kind === "folder" ? "—" : sizeLabel(entry.size)}</span>
              <span className="fm-date" title={entry.modified === null ? "" : new Date(entry.modified * 1000).toLocaleString()}>
                {dateLabel(entry.modified)}
              </span>
            </div>;
          })}
        </div>)}
    </div>
    <div className="fm-pane-foot">
      <span className="fm-truncate">{dir.draft !== null ? "回车打开路径 · Esc 还原" : loading && listing ? "刷新中…" : rows.length + " 项"}
        {dir.draft === null && picked.length > 0 && " · 已选 " + picked.length + " 项"}
        {dir.draft === null && includesFolders && " · 文件夹传输包含隐藏项"}</span>
      <button className="fm-send" disabled={!ready || !picked.length} onClick={() => send(picked)}>
        {remote && <Icon name="back" />}{action}{!remote && <Icon name="right" />}
      </button>
    </div>
    {dropping && <div className="fm-drop">
      <Icon name={remote ? "right" : "back"} size={30} />
      <strong>松开以{remote ? "上传" : "下载"}到</strong>
      <span>{path}</span>
    </div>}
  </section>;
}
