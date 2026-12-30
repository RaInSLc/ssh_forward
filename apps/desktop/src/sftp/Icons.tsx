const paths = {
  back: "M20 12H4m7-7-7 7 7 7",
  up: "M12 20V4m-7 7 7-7 7 7",
  down: "M12 4v16m-7-7 7 7 7-7",
  right: "M4 12h16m-7-7 7 7-7 7",
  home: "m3 10 9-7 9 7v10H3zM9 20v-7h6v7",
  refresh: "M20 10a8 8 0 1 0-2 7m2-13v6h-6",
  new: "M12 20H3V5h7l2 3h9v5m-5 5h6m-3-3v6",
  monitor: "M3 4h18v13H3zM12 17v3m-5 0h10",
  server: "M3 4h18v6H3zm0 10h18v6H3zM7 7h.2M7 17h.2",
  transfer: "M3 8h17l-5-5m6 13H4l5 5",
  terminal: "M3 4h18v16H3zm4 5 3 3-3 3m6 0h4",
  power: "M12 3v9m-5-6a8.5 8.5 0 1 0 10 0",
  search: "M17 10a7 7 0 1 0-14 0 7 7 0 1 0 14 0zm-2 5 6 6",
  folder: "M3 19V5h7l2 3h9v11z",
  eye: "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zm13 0a3 3 0 1 0-6 0 3 3 0 1 0 6 0",
  hide: "m3 3 18 18M9 5a10 10 0 0 1 3 0c6 0 10 7 10 7s-1 2-3 4m-4 3q-2 1-3 0C6 19 2 12 2 12s1-3 4-5",
  close: "M6 6l12 12M6 18 18 6",
  check: "m4 12 5 5L20 6",
  moon: "M20 15A9 9 0 0 1 9 4a9 9 0 1 0 11 11Z",
  sun: "M17 12a5 5 0 1 0-10 0 5 5 0 1 0 10 0zM12 1v2m0 18v2M1 12h2m18 0h2M4 4l1 1m14 14 1 1M4 20l1-1M19 5l1-1",
  chevron: "m7 10 5 5 5-5",
  alert: "M12 8v5m0 3v.2M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0Z",
  link: "M10 13a4 4 0 0 0 6 0l4-4a4 4 0 0 0-6-6l-2 2M14 11a4 4 0 0 0-6 0l-4 4a4 4 0 1 0 6 6l2-2",
  file: "M5 3h9l5 5v13H5zM14 3v6h5M9 13h6m-6 4h4",
};

export type IconName = keyof typeof paths;

export function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  return <svg width={size} height={size} aria-hidden="true" viewBox="0 0 24 24" fill="none"
    stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
    <path d={paths[name]} />
  </svg>;
}

export function EntryIcon({ kind, name }: { kind: string; name: string }) {
  if (kind === "folder") return <svg aria-hidden="true" width="19" height="19" viewBox="0 0 24 24">
    <path fill="#e79e2c" d="M1.5 6a2 2 0 0 1 2-2H10l2.5 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-17a2 2 0 0 1-2-2Z" />
    <rect x="1.5" y="8" width="21" height="12" rx="2" fill="#ffc85b"/>
  </svg>;
  const color = /\.(xlsx?|csv|json|py)$/i.test(name) ? "green"
    : /\.(pdf|pptx?|exe)$/i.test(name) ? "red"
    : /\.(zip|tar|gz|7z|rar|jpe?g|png|svg|webp)$/i.test(name) ? "purple" : "blue";
  return <span className={"fm-file-icon " + color}>
    <Icon name={kind === "link" ? "link" : "file"} size={18} />
  </span>;
}
