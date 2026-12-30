import { useEffect, useRef, useState } from "react";
import { Icon } from "./Icons";
import { committing, destination, join, pending, sizeLabel, targetPath, type Entry, type Task } from "./model";
import type { useQueue } from "./useQueue";

type Queue = ReturnType<typeof useQueue>;

function Summary({ task }: { task: Task }) {
  const { progress, state, rate } = task;
  if (state === "paused") return <span>待恢复 · 尚未开始</span>;
  if (state === "uncertain") return <span className="fm-task-error">结果待核对 · {task.error}</span>;
  if (state === "error") return <span title={task.error} className="fm-task-error">{task.error}</span>;
  if (state === "cancelled") return <span>已取消</span>;
  if (state === "queued") return <span>{task.receipt ? "等待核对" : "等待传输"}</span>;
  if (state === "done") return <span className="fm-task-done">
    <Icon name="check" size={14} /> 已完成 · {task.checked ? "目标已核对" : "已校验"} · {sizeLabel(progress?.bytes ?? task.request.size)}
  </span>;
  if (task.refreshing) return <span>内容核对完成，正在刷新接收目录…</span>;
  if (progress?.phase === "publishing") return <span>正在确认保存结果…</span>;
  if (progress?.phase === "finalizing") return <span>已保存，正在核对最终内容…</span>;
  if (task.cancelling) return <span>正在取消…</span>;
  if (task.receipt) return <span>正在只读核对目标内容…</span>;
  if (progress?.phase === "verifying") return <span>正在校验源和临时目标…</span>;
  if (!progress || progress.scanning) return <span>正在检查文件…</span>;
  const percent = progress.total ? progress.bytes / progress.total : progress.finished / Math.max(progress.items, 1);
  return <div className="fm-progress">
    <div>
      <span>{sizeLabel(progress.bytes)} / {sizeLabel(progress.total)}</span>
      {!!rate && <span>平均 {sizeLabel(rate)}/s</span>}
      <b>{Math.floor(Math.min(1, percent) * 100)}%</b>
    </div>
    <progress max="1" value={percent} aria-label="当前传输进度" />
  </div>;
}

export function TransferQueue({ queue, online }: { queue: Queue; online: boolean }) {
  const { tasks } = queue;
  const [collapsed, setCollapsed] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const clearable = tasks.some((t) => !pending(t) && !t.receipt && t.state !== "paused");
  const paused = queue.paused;
  const uncertain = tasks.filter((t) => t.state === "uncertain").length;
  const waiting = tasks.filter((task) => task.state === "queued").length;
  const errors = tasks.filter((task) => task.state === "error").length;
  const complete = tasks.filter((task) => task.state === "done").length;
  const running = tasks.find((task) => task.state === "running");

  useEffect(() => {
    if (tasks.length) setCollapsed(false);
  }, [tasks.length]);
  useEffect(() => {
    const row = list.current?.querySelector(".fm-task.running");
    row?.scrollIntoView?.({ block: "nearest" });
  }, [running?.request.id, collapsed]);

  return <section className={"fm-queue" + (collapsed ? " collapsed" : "")} aria-label="传输队列">
    <div className="fm-queue-head">
      <Icon name="transfer" size={17} />
      <strong>传输队列</strong>
      {tasks.length > 0 && <div className="fm-counts" aria-live="polite">
        {running && <span>进行中 1</span>}
        {waiting > 0 && <span>等待 {waiting}</span>}
        {paused > 0 && <span>待恢复 {paused}</span>}
        {uncertain > 0 && <span className="fm-failed">待核对 {uncertain}</span>}
        {complete > 0 && <span>已完成 {complete}</span>}
        {errors > 0 && <span className="fm-failed">失败 {errors}</span>}
      </div>}
      <div className="fm-queue-tools">
        {queue.busy && (!queue.saving || waiting > 0) && <button onClick={() => queue.cancel()}>
          {queue.saving ? "取消后续任务" : "全部取消"}
        </button>}
        {clearable && <button onClick={queue.clear}>清除记录</button>}
        {tasks.length > 0 && <button className="fm-tool" title={collapsed ? "展开队列" : "收起队列"}
          aria-expanded={!collapsed} onClick={() => setCollapsed(!collapsed)}>
          <Icon name="chevron" />
        </button>}
        {!tasks.length && <small>同名文件不会被覆盖</small>}
      </div>
    </div>
    {!tasks.length && <div className="fm-tip">
      将文件或文件夹拖到另一栏，或选中后点击「上传」或「下载」
    </div>}
    {!!tasks.length && !collapsed && <div className="fm-tasks" ref={list}>
      {tasks.map((task) => {
        const { request: req } = task;
        const target = destination(req);
        const action = task.state === "paused" ? "恢复" : "重试";
        const check = task.missing ? "再次核对" : "核对目标";
        const from = req.upload ? req.localDir : req.remoteDir;
        return <div key={req.id} className={"fm-task " + task.state}>
          <span className={"fm-direction " + (req.upload ? "upload" : "download")}>
            <Icon name={req.upload ? "right" : "back"} size={14} />{req.upload ? "上传" : "下载"}
          </span>
          <div className="fm-task-name" title={from + " → " + target}>
            <bdi className="fm-truncate">{req.name}</bdi>
            <small className="fm-truncate">{target}</small>
          </div>
          <Summary task={task} />
          <div className="fm-task-actions">
            {pending(task) ? <button disabled={task.cancelling || committing(task)} aria-label={"取消 " + req.name}
              title={task.refreshing ? "停止等待并保留原回执" : committing(task) ? "正在确认保存结果，已无法取消" : undefined}
              onClick={() => queue.cancel(req.id)}>{task.refreshing ? "停止等待" : "取消"}</button>
              : task.receipt ? <>
                <button disabled={!online || !queue.canCheck(task)} aria-label={check + " " + req.name}
                  title={check + " · " + targetPath(req)} onClick={() => queue.check(task)}>{check}</button>
                {task.missing && <button aria-label={"重新传输当前版本 " + req.name}
                  title="需打开原来源目录和接收目录，并确认当前版本"
                  disabled={!online || !queue.canRetry(task)}
                  onClick={() => queue.retry(task)}>重新传输当前版本</button>}
              </> : task.state !== "done" && <button disabled={!online || !queue.canRetry(task)}
                title={action + " · " + target} aria-label={action + " " + req.name}
                onClick={() => queue.retry(task)}>{action}</button>}
            {task.state === "paused" && <button title="放弃尚未开始的任务" aria-label={"放弃 " + req.name}
              onClick={() => queue.abandon(req.id)}>放弃</button>}
          </div>
          {(task.receipt || task.temporary) && <div className="fm-receipt-paths">
            {task.receipt && <><span>原目标</span><bdi>{targetPath(req)}</bdi></>}
            {task.temporary && <>
              <span>{queue.temporaryLabel(task)}</span><bdi>{targetPath(req, task.temporary)}</bdi>
            </>}
          </div>}
        </div>;
      })}
    </div>}
    <QueuePrompt queue={queue} online={online} />
  </section>;
}

function describeVersion(entry: Entry) {
  const size = entry.kind === "folder" ? "目录" : entry.size === null ? "大小未知" : entry.size + " 字节";
  if (entry.modified === null) return size + " · 修改时间未知";
  const time = new Date(entry.modified * 1000).toLocaleString("zh-CN", { hour12: false });
  const fraction = entry.stamp ? "." + entry.stamp.slice(-9).padStart(9, "0") : "";
  return size + " · " + time + fraction;
}

function QueuePrompt({ queue, online }: { queue: Queue; online: boolean }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const change = queue.confirmation;
  useEffect(() => {
    if (change) dialog.current?.showModal?.();
  }, [change]);
  if (!change) return null;
  const { task } = change;
  const { upload, localDir, remoteDir, name } = task.request;
  const source = join(upload ? localDir : remoteDir, name, !upload);
  const title = change.kind === "check" ? "核对原目标" : task.receipt ? "重新传输当前版本"
    : task.changed || task.request.size !== change.version.size || task.request.modified !== change.version.modified
      || task.request.stamp !== change.version.stamp ? "源文件已变化" : "确认当前内容";
  const enabled = online && (change.kind === "check" ? queue.canCheck(task) : queue.canRetry(task));
  return <dialog className="fm-prompt fm-version-prompt" aria-label={title} ref={dialog}
    onCancel={queue.dismiss} open={typeof HTMLDialogElement === "undefined" || !HTMLDialogElement.prototype.showModal}>
    <strong>{title}</strong>
    {change.kind === "check" ? <>
      <p>接收栏未打开原目录。将按回执只读核对以下{upload ? "远程" : "本地"}目标，不会重新传输或修改文件。</p>
      <p>原目标 <bdi>{targetPath(task.request)}</bdi></p>
    </> : <>
      {task.receipt && <p className="fm-task-error">确认后将放弃原回执，无法再核对上次传输的内容。同名目标不会被覆盖。</p>}
      <p>{change.reason}确认后将{upload ? "上传" : "下载"}当前内容。</p>
      <p>原记录　{describeVersion(task.request)}<br />
        当前版本　{describeVersion(change.version)}<br />
        来源 <bdi>{source}</bdi><br />
        目标 <bdi>{targetPath(task.request)}</bdi></p>
    </>}
    {task.receipt && task.temporary && <p>可能的临时项 <bdi>{targetPath(task.request, task.temporary)}</bdi></p>}
    <div>
      <button autoFocus onClick={queue.dismiss}>取消</button>
      <button className="fm-create" disabled={!enabled} onClick={queue.approve}>
        {change.kind === "check" ? "确认只读核对" : "确认传输当前版本"}
      </button>
    </div>
  </dialog>;
}
