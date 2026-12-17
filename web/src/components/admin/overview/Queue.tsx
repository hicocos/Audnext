import { ChevronRight, CirclePause, CirclePlay, ListChecks } from "lucide-react";
import { Link } from "react-router";
import { GlassButton } from "@/components/glass";
import { jobKinds, jobProgress, jobStates } from "@/lib/admin";
import { formatMediaDuration, formatPoints } from "@/lib/format";
import { queueCounts } from "@/lib/overview";
import type { AdminOverview } from "@/lib/types";

export function Queue({ data, open }: { data: AdminOverview; open: () => void }) {
  const { active, waiting, failed } = queueCounts(data.queues);
  const jobs = data.running ?? [];
  return (
    <section className="desk-panel desk-queue">
      <div className="desk-heading">
        <h2>任务队列</h2>
        <button type="button" className="desk-link" onClick={open}>
          {data.paused ? "已暂停" : !data.worker_claiming ? "未连接" : "管理队列"}
          <ChevronRight size={14} />
        </button>
      </div>
      {active || waiting || failed ? (
        <div className="queue-summary">
          <button type="button" onClick={open}>
            <strong>{formatPoints(active)}</strong>执行中
          </button>
          <button type="button" onClick={open}>
            <strong>{formatPoints(waiting)}</strong>等待中
          </button>
          <Link to="/admin/jobs?state=failed" data-warn={!!failed || undefined}>
            <strong>{formatPoints(failed)}</strong>已失败
          </Link>
        </div>
      ) : (
        <div className="queue-idle">
          <ListChecks size={22} />
          <span>{data.paused ? "已暂停领取新任务" : "当前没有排队或执行中的任务"}</span>
        </div>
      )}
      {jobs.map((job) => {
        const { processed, total } = job.progress;
        return (
          <Link className="running-job" key={job.job_id} to={"/admin/jobs?job=" + job.job_id}>
            <span className="truncate">{job.library || jobKinds[job.kind]}</span>
            <span>{job.state === "cancel_requested" ? "正在取消" : jobProgress(job.progress)}</span>
            {total != null && total > 0 && (
              <progress aria-label={jobKinds[job.kind]} value={processed} max={total} />
            )}
          </Link>
        );
      })}
      <Link to="/admin/jobs" className="desk-link mt-auto">
        全部任务 <ChevronRight size={14} />
      </Link>
    </section>
  );
}

export function QueueDetail({
  data,
  disabled,
  toggle,
}: {
  data: AdminOverview;
  disabled: boolean;
  toggle: () => void;
}) {
  return (
    <div className="desk-explanation">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <strong>
          {data.paused ? "已暂停领取任务" : data.worker_claiming ? "任务服务在线" : "任务服务未连接"}
        </strong>
        <GlassButton size="sm" onClick={toggle} disabled={disabled}>
          {data.paused ? <CirclePlay size={16} /> : <CirclePause size={16} />}
          {data.paused ? "恢复任务领取" : "暂停任务领取"}
        </GlassButton>
      </div>
      {data.scan_automation && (
        <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
          自动扫描{!data.scan_automation.enabled || data.scan_automation.worker_interval_seconds === 0
            ? "已关闭"
            : `等待文件稳定 ${data.scan_automation.debounce_seconds} 秒`}
          {data.scan_automation.cleanup.pending_runs > 0
            ? `，另有 ${formatPoints(data.scan_automation.cleanup.pending_runs)} 份临时清单待清理。`
            : "，临时清单已清理。"}
        </p>
      )}
      {!data.queues.length && <p>没有排队中、执行中或失败的任务。</p>}
      {data.queues.map((row) => (
        <Link
          key={row.kind + row.state}
          to={"/admin/jobs?type=" + row.kind + "&state=" + row.state}
          className="affected-entry"
        >
          <span>
            <strong>{jobKinds[row.kind] || row.kind}</strong>
            {row.oldest_wait_seconds !== null && (
              <small>最长等待 {formatMediaDuration(row.oldest_wait_seconds * 1000)}</small>
            )}
          </span>
          <span>
            {jobStates[row.state] || row.state} · {formatPoints(row.count)}
          </span>
          <ChevronRight size={16} />
        </Link>
      ))}
    </div>
  );
}
