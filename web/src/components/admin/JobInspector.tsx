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
import { jobTitle, jobStates, jobActive, jobProgress } from "@/lib/admin";
import { formatFullDateTime } from "@/lib/format";
import type { Job, OpLibrary, ScanBindings } from "@/lib/types";
import { GlassBadge, GlassButton, GlassModal, InfoCallout } from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import { JobEvidence } from "./JobEvidence";

interface BatchDetail {
  job: Job;
  snapshot: { targets: { title: string; item_id: string; revision: number }[]; tags: string[] };
  results: { item_id: string; state: string; revision: number | null; generation: number }[];
}

export function JobStatus({ state }: { state: string }) {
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

function BatchResults({ id, retry, busy }: { id: string; retry: () => void; busy: boolean }) {
  const { data, error, reload, loading } = useAccountData<BatchDetail>("/operations/batches/" + id);
  if (loading) return <PageLoading />;
  if (error)
    return (
      <InfoCallout tone="warning">
        {error}{" "}
        <button className="underline" onClick={reload}>
          重试
        </button>
      </InfoCallout>
    );
  if (!data) return null;
  const results = new Map(data.results.map((item) => [item.item_id, item.state]));
  const canRetry =
    !jobActive(data.job.state) &&
    data.snapshot.targets.some(
      (t) => !results.has(t.item_id) || results.get(t.item_id) === "authorization_changed",
    );
  return (
    <section className="space-y-2">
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
    active && !busy,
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
        const next = await accountRequest<Job>(path + id + "/retry", "POST", undefined, crypto.randomUUID());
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
                <JobStatus state={job.state} />
                <span className="font-medium tabular-nums">{jobProgress(job.progress)}</span>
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
              {job.progress.total != null && job.progress.total > 0 && (
                <progress
                  className="block h-2 w-full accent-[var(--accent)]"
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
                  ["任务 ID", id],
                  ["提交时间", formatFullDateTime(job.submitted_at)],
                  ["开始时间", job.started_at && formatFullDateTime(job.started_at)],
                  ["结束时间", job.ended_at && formatFullDateTime(job.ended_at)],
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
                {job.retry_of_job_id && (
                  <button
                    className="w-fit text-[var(--accent)] underline"
                    type="button"
                    onClick={() => onJob(job.retry_of_job_id!)}
                  >
                    查看原任务
                  </button>
                )}
              </dl>
            </div>
            {job.newest_error_code && (
              <InfoCallout tone="warning" title="最近的错误">
                <Diagnostic code={job.newest_error_code} />
              </InfoCallout>
            )}
            {job.type === "scan" && (
              <div className="grid grid-cols-2 gap-3 rounded-xl bg-[var(--glass-bg-subtle)] p-3.5 text-xs sm:grid-cols-4">
                {[
                  ["检查文件", job.scan_counts.enumerated],
                  ["复用缓存", job.scan_counts.cache_hits],
                  ["音频解析", job.scan_counts.probe_calls],
                  ["更新书目", job.scan_counts.catalog_writes],
                ].map(([label, value]) => (
                  <div key={label}>
                    <p className="text-[var(--ink-muted)]">{label}</p>
                    <p className="mt-1 text-lg font-semibold">{value}</p>
                  </div>
                ))}
                {!!elapsed && (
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
                retry={() => action("batch")}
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
              {["failed", "cancelled"].includes(job.state) && job.type !== "catalog_batch" && (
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
