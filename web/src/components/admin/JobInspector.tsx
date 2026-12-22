import { randomUUID } from "@/lib/browser";
import { Diagnostic } from "@/components/admin/Diagnostic";
import { RefreshButton } from "@/components/glass";
import { useState } from "react";
import { Link } from "react-router";
import { RotateCcw, XCircle } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import { jobTitle, jobStates, jobActive, jobNeedsRefresh, jobProgressLabel } from "@/lib/admin";
import { formatClock, formatFullDateTime } from "@/lib/format";
import type { Job, OpLibrary, ScanBindings } from "@/lib/types";
import { GlassBadge, GlassButton, GlassModal, InfoCallout } from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import { JobEvidence } from "./JobEvidence";

interface BatchDetail {
  job: Job;
  snapshot: { targets: { title: string; item_id: string; revision: number }[]; tags: string[] };
  results: { item_id: string; state: string; revision: number | null; generation: number }[];
}

export function JobStatus({ job }: { job: Job }) {
  const { state } = job;
  if (job.reconciled_by) return <GlassBadge tone="success">已核对恢复</GlassBadge>;
  if (job.retry)
    return job.retry.state === "succeeded" ? (
      <GlassBadge tone="success">重试已成功</GlassBadge>
    ) : (
      <GlassBadge tone="warning">重试中</GlassBadge>
    );
  const books = job.type === "scan" && job.scan_counts?.books;
  if (state === "succeeded" && books && (books.invalid > 0 || books.pending > 0))
    return <GlassBadge tone="warning">完成，有异常</GlassBadge>;
  if (state === "succeeded" && job.retry_of_job_id)
    return <GlassBadge tone="success">重试成功</GlassBadge>;
  return (
    <GlassBadge
      tone={
        state === "succeeded"
          ? "success"
          : state === "failed"
            ? "danger"
            : state === "cancelled"
              ? "neutral"
              : "warning"
      }
    >
      {jobStates[state] || state}
    </GlassBadge>
  );
}

function BatchResults({ id, retry, busy }: { id: string; retry?: () => void; busy: boolean }) {
  const { data, error, reload, loading } = useAccountData<BatchDetail>("/operations/batches/" + id);
  if (loading && !data) return <PageLoading />;
  const warning = error && (
      <InfoCallout tone="warning">
        {error}{" "}
        <button className="underline" onClick={reload}>
          重试
        </button>
      </InfoCallout>
    );
  if (!data) return warning || null;
  const results = new Map(data.results.map((item) => [item.item_id, item.state]));
  const canRetry =
    retry &&
    !jobActive(data.job.state) &&
    data.snapshot.targets.some(
      (t) => !results.has(t.item_id) || results.get(t.item_id) === "authorization_changed",
    );
  return (
    <section className="space-y-2">
      {warning}
      <h3 className="font-semibold">批量标签 · {data.snapshot.tags.join("、") || "清空全部标签"}</h3>
      {data.snapshot.targets.map((target) => {
        const result = results.get(target.item_id);
        return (
          <Link
            key={target.item_id}
            to={"/admin/catalog?item=" + target.item_id}
            className="flex flex-wrap items-center justify-between gap-1 rounded-xl bg-[var(--glass-bg-subtle)] px-3 py-2.5 hover:text-[var(--accent)]"
          >
            <span>{target.title}</span>
            <span className="text-xs">{result ? jobStates[result] || result : "未处理"}</span>
          </Link>
        );
      })}
      {canRetry && (
        <GlassButton size="sm" loading={busy} onClick={retry}>
          重试未处理项
        </GlassButton>
      )}
    </section>
  );
}

export function JobInspector({
  id,
  libraries,
  close,
  onJob,
  showCatalogLink = true,
}: {
  id: string;
  libraries: Pick<OpLibrary, "library_id" | "name">[];
  close: () => void;
  onJob: (id: string) => void;
  showCatalogLink?: boolean;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const { data: job, error, loading, reload } = useAccountData<Job>("/jobs/" + id);
  const roots = useAccountData<ScanBindings>(
    job?.type === "scan" && job.library_id && job.root_id
      ? "/operations/libraries/" + job.library_id + "/roots"
      : null,
  );
  const targetRoot = roots.data?.items.find((r) => r.root_id === job?.root_id);
  const [showLog, setShowLog] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [busy, setBusy] = useState(false);
  const active = job ? jobActive(job.state) : false;
  useVisibleRefresh(
    !!job && jobNeedsRefresh(job) && !busy,
    () => {
      if (!loading) reload();
    },
    2500,
  );

  async function action(kind: "cancel" | "retry" | "batch") {
    if (busy) return;
    setBusy(true);
    try {
      if (kind === "cancel") {
        await accountRequest("/jobs/" + id + "/cancel", "POST");
        notify("已提交取消请求", "success");
        reload();
      } else {
        const path = kind === "batch" ? "/operations/batches/" : "/jobs/";
        const next = await accountRequest<Job>(path + id + "/retry", "POST", undefined, randomUUID());
        notify("重试任务已提交", "success");
        onJob(next.job_id);
      }
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
      setCancelling(false);
    }
  }
  const elapsed = job?.started_at
    ? Math.max(
        0.001,
        (Date.parse(job.ended_at || new Date().toISOString()) - Date.parse(job.started_at)) / 1000,
      )
    : 0;
  const name = libraries.find((lib) => lib.library_id === job?.library_id)?.name;
  const scan = job?.type === "scan" ? job.scan_counts : undefined;
  const retry = job?.retry;
  const resolved = !!job?.reconciled_by || retry?.state === "succeeded";
  const books = scan?.books;
  const walking = scan && !job?.target_id && !scan.enumerated && job?.state === "running";
  const firstBook = job?.state === "running" && scan && scan.enumerated > 0 &&
    (!books || books.available + books.invalid + books.pending === 0);
  return (
    <GlassModal
      open
      onClose={() => !busy && close()}
      size="lg"
      title={job ? jobTitle(job) : "任务详情"}
      subtitle={name}
    >
      <div className="space-y-4 text-sm">
        {error && (
          <InfoCallout tone="warning">
            {error}{" "}
            <button className="underline" type="button" onClick={reload}>
              重新加载
            </button>
          </InfoCallout>
        )}
        {loading && !job && <PageLoading />}
        {job && (
          <>
            <div className="space-y-3">
              <div className="flex flex-wrap items-center gap-2">
                <JobStatus job={job} />
                {retry ? (
                  <button
                    type="button"
                    className="min-h-9 font-medium text-[var(--accent)] underline"
                    onClick={() => onJob(retry.job_id)}
                  >
                    {resolved ? "查看重试结果" : "查看重试进度"}
                  </button>
                ) : (
                  <span className="font-medium tabular-nums">
                    {jobProgressLabel(job)}
                    {scan && !!job.progress.total && (
                      <span className="ml-2 text-xs">
                        {Math.floor((1000 * job.progress.processed) / job.progress.total) / 10}%
                      </span>
                    )}
                  </span>
                )}
                <RefreshButton
                  failed={!!error}
                  size="sm"
                  variant="subtle"
                  loading={loading}
                  onClick={reload}
                  className="ml-auto"
                >
                  刷新
                </RefreshButton>
              </div>
              {walking ? (
                <progress className="job-progress" aria-label="正在遍历目录" />
              ) : !retry && job.progress.total != null && job.progress.total > 0 && (
                <progress
                  className="job-progress"
                  aria-label="任务进度"
                  value={job.progress.processed}
                  max={job.progress.total}
                />
              )}
              {job.type === "scan" && (
                <div className="rounded-xl bg-[var(--accent-soft)] p-3 text-sm leading-relaxed">
                  <p className="font-semibold">扫描范围</p>
                  <p className="select-text break-all text-[var(--ink-secondary)]">
                    {job.root_id
                      ? targetRoot?.path || "指定目录 #" + job.root_id.slice(0, 8)
                      : job.target_id
                        ? "指定书目"
                        : "提交时绑定的所有目录"}
                  </p>
                  {!!job.local_count && (
                    <p>本次只核对 {job.local_count} 处变动，不更新整个目录的覆盖状态。</p>
                  )}
                  {showCatalogLink && job.state === "succeeded" && job.library_id && (
                    <Link
                      className="mt-1 inline-flex min-h-9 items-center font-semibold text-[var(--accent)]"
                      to={"/admin/catalog?library=" + job.library_id}
                    >
                      查看书库书目
                    </Link>
                  )}
                </div>
              )}
              <dl className="grid gap-1.5 text-xs leading-relaxed text-[var(--ink-secondary)]">
                {[
                  [retry ? "原任务 ID" : "任务 ID", id],
                  ["提交时间", formatFullDateTime(job.submitted_at)],
                  ["开始时间", job.started_at && formatFullDateTime(job.started_at)],
                  ["结束时间", job.ended_at && formatFullDateTime(job.ended_at)],
                  ["执行用时", elapsed > 0 ? (elapsed < 1 ? "不到 1 秒" : formatClock(elapsed * 1000)) : null],
                  ["执行次数", job.attempt_count + " / " + job.max_attempts],
                ].map(
                  ([label, value]) =>
                    value && (
                      <div key={label} className="flex gap-3">
                        <dt className="w-16 shrink-0 text-[var(--ink-muted)]">{label}</dt>
                        <dd className="min-w-0 select-text break-all">{value}</dd>
                      </div>
                    ),
                )}
              </dl>
              {job.reconciled_by && (
                <button className="min-h-9 text-[var(--accent)] underline" type="button" onClick={() => onJob(job.reconciled_by!)}>
                  查看恢复扫描
                </button>
              )}
              {job.retry_of_job_id && (
                <button
                  className="min-h-9 text-[var(--accent)] underline"
                  type="button"
                  onClick={() => onJob(job.retry_of_job_id!)}
                >
                  查看原任务
                </button>
              )}
            </div>
            {job.newest_error_code && (
              <InfoCallout
                tone={resolved || job.state === "deferred" ? "info" : "warning"}
                title={job.state === "deferred" ? "延后原因" : retry || resolved ? "原任务失败原因" : "最近的错误"}
              >
                <Diagnostic code={job.newest_error_code} />
              </InfoCallout>
            )}
            {scan && (
              <div className="grid grid-cols-2 gap-3 rounded-xl bg-[var(--glass-bg-subtle)] p-3.5 text-xs sm:grid-cols-4">
                {[
                  ["发现音频", scan.enumerated],
                  ["复用缓存", scan.cache_hits],
                  ["音频解析", scan.probe_calls],
                  ["更新书目", scan.catalog_writes],
                ].map(([label, value]) => (
                  <div key={label}>
                    <p className="text-[var(--ink-muted)]">{label}</p>
                    <p className="mt-1 text-lg font-semibold">{value.toLocaleString("zh-CN")}</p>
                  </div>
                ))}
                {scan.walked_entries != null && !job.target_id && (
                  <p className="col-span-full text-[var(--ink-secondary)]">
                    已遍历 {scan.walked_entries.toLocaleString("zh-CN")} 个目录项
                    {job.state === "failed" && !scan.enumerated && !scan.probe_calls && "，尚未开始处理音频"}
                  </p>
                )}
                {firstBook ? (
                  <p className="col-span-full text-[var(--ink-secondary)]">
                    正在核对音轨，每本书核对完成后就会入库。
                  </p>
                ) : job.state === "succeeded" && !job.target_id && scan.enumerated === 0 ? (
                  <p className="col-span-full text-[var(--ink-secondary)]">
                    目录已检查完，未发现支持的音频文件。
                  </p>
                ) : !walking && books && (
                  <p className="col-span-full">
                    可用 {books.available} 本 · 待复查 {books.pending} 本 · 无效 {books.invalid} 本
                    {(books.invalid > 0 || (job.state !== "deferred" && books.pending > 0)) && (
                      <span className="block text-[var(--warning)]">请展开下方执行记录查看异常原因。</span>
                    )}
                  </p>
                )}
                {!!elapsed && job.progress.processed > 0 && (
                  <p className="col-span-full text-[var(--ink-secondary)]">
                    平均每秒处理 {(job.progress.processed / elapsed).toFixed(1)} 个文件
                  </p>
                )}
              </div>
            )}
            {job.type === "catalog_batch" && (
              <BatchResults
                key={job.state + ":" + job.progress.processed}
                id={id}
                busy={busy}
                retry={retry ? undefined : () => action("batch")}
              />
            )}
            <div className="flex flex-wrap gap-2">
              <GlassButton onClick={() => setShowLog(!showLog)} aria-expanded={showLog}>
                {showLog ? "收起执行记录" : job.type === "scan" ? "执行记录与诊断" : "查看执行记录"}
              </GlassButton>
              {active && job.state !== "cancel_requested" && job.type !== "on_demand" && (
                <GlassButton variant="danger" disabled={busy} onClick={() => setCancelling(true)}>
                  <XCircle size={16} />
                  取消任务
                </GlassButton>
              )}
              {!retry && !resolved && ["failed", "cancelled"].includes(job.state) && job.type !== "catalog_batch" && (
                <GlassButton variant="tinted" loading={busy} onClick={() => action("retry")}>
                  <RotateCcw size={16} />
                  重试任务
                </GlassButton>
              )}
            </div>
            {showLog && <JobEvidence job={job} key={job.state + job.generation} />}
          </>
        )}
      </div>
      <GlassModal
        open={cancelling}
        onClose={() => !busy && setCancelling(false)}
        title="取消任务"
        size="sm"
        footer={
          <>
            <GlassButton onClick={() => setCancelling(false)} disabled={busy}>
              保留任务
            </GlassButton>
            <GlassButton variant="danger" loading={busy} onClick={() => action("cancel")}>
              确认取消
            </GlassButton>
          </>
        }
      >
        <p className="text-sm leading-7">正在运行的任务会在安全位置停止，已经写入的内容会保留。</p>
      </GlassModal>
    </GlassModal>
  );
}
