import { randomUUID } from "@/lib/browser";
import { RemoveRecords } from "@/components/RemoveRecords";
import { RefreshButton } from "@/components/glass";
import { useState } from "react";
import { useLocation, useSearchParams } from "react-router";
import { ArrowUpRight, Brush, SlidersHorizontal, Search } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useOperationLibraries } from "@/hooks/useOperationLibraries";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import { jobActive, jobKinds, jobNeedsRefresh, jobProgressLabel, jobStates, jobTitle } from "@/lib/admin";
import { formatShortDateTime, UUID_RE } from "@/lib/format";
import type { Job, Page } from "@/lib/types";
import {
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassSelect,
  GlassSlideToConfirm,
  GlassSwitch,
  InfoCallout,
  SectionHeader,
} from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import { JobInspector, JobStatus } from "@/components/admin/JobInspector";
import { ScanLoading, ScanSettings } from "@/components/admin/ScanSettings";
import { CursorPager } from "@/components/CursorPager";

const states = ["queued", "running", "retry_wait", "cancel_requested", "failed", "deferred", "cancelled", "succeeded"];

function Cleanup({ close, onJob }: { close: () => void; onJob: (id: string) => void }) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [scope, setScope] = useState("derived_cache");
  const [busy, setBusy] = useState(false);
  async function submit() {
    setBusy(true);
    try {
      const job = await accountRequest<Job>("/jobs", "POST", { type: "cleanup", scope }, randomUUID());
      notify("清理任务已提交", "success");
      onJob(job.job_id);
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  }
  return (
    <GlassModal open onClose={() => !busy && close()} size="sm" title="清理播放缓存">
      <div className="space-y-5">
        <GlassSelect
          label="清理范围"
          value={scope}
          disabled={busy}
          onChange={(event) => setScope(event.target.value)}
        >
          <option value="derived_cache">可重建的转码缓存</option>
          <option value="orphan_attempts">残留的临时转码文件</option>
        </GlassSelect>
        <p className="text-sm leading-7 text-[var(--ink-secondary)]">
          影响全站书库。原始音频将保留，部分文件在下次播放时需要重新转码。
        </p>
        <GlassSlideToConfirm key={scope} disabled={busy} label="滑动提交清理任务" onConfirm={submit} />
      </div>
    </GlassModal>
  );
}

export function AdminJobsPage() {
  const { profile, accountRequest } = useApp();
  const { notify } = useToast();
  const [search, setSearch] = useSearchParams();
  const { state } = useLocation();
  const [dialog, setDialog] = useState<"cleanup" | "find" | null>(null);
  const [filters, setFilters] = useState(false);
  const [input, setInput] = useState("");
  const scope = useOperationLibraries();
  const manageable = scope.libraries.filter((lib) => lib.manage);
  const type = Object.keys(jobKinds).find((key) => key === search.get("type")) || "";
  const filter = states.find((key) => key === search.get("state")) || "";
  const current = search.get("job");
  const libraryId = UUID_RE.test(search.get("scope") || "") ? search.get("scope")! : "";
  const filterCount = [type, filter, libraryId].filter(Boolean).length;
  const includeQuiet = search.get("history") === "all";
  const canHide = (!type || type === "scan") && (!filter || filter === "succeeded") &&
    (!!manageable.length || (scope.loading && !scope.libraries.length));
  const params = new URLSearchParams({ limit: "25", include_total: "true" });
  if (!includeQuiet) params.set("hide_unchanged", "true");
  if (libraryId) params.set("library_id", libraryId);
  if (type) params.set("type", type);
  if (filter) params.set("state", filter);
  if (search.get("page")) params.set("cursor", search.get("page")!);
  const { data, error, loading, reload } = useAccountData<Page<Job>>("/jobs?" + params);
  const rows = data?.items || [];
  const active = rows.some(jobNeedsRefresh);
  useVisibleRefresh(
    (active || (!!manageable.length && !search.has("page"))) && !current && !dialog,
    () => {
      if (!loading) reload();
    },
    active ? 8000 : 15000,
  );

  const setFilter = (key: string, value: string) => {
    const next = new URLSearchParams(search);
    next.delete("page");
    if (value) next.set(key, value);
    else next.delete(key);
    setSearch(next, { replace: true });
  };
  function afterRemoval(all = false) {
    if (search.has("page") && (all || (rows.length === 1 && !data?.next_cursor))) setFilter("page", "");
    reload();
  }

  function showJob(id?: string) {
    if (id && !UUID_RE.test(id)) {
      notify("请输入完整的任务 ID", "error");
      return;
    }
    setDialog(null);
    const next = new URLSearchParams(search);
    if (id) next.set("job", id);
    else next.delete("job");
    setSearch(next, { replace: true, state });
    if (!id) reload();
  }

  return (
    <div className="space-y-5">
      <SectionHeader
        title={manageable.length || profile?.administrator ? "扫描入库" : "任务记录"}
        actions={
          profile?.administrator && (
            <GlassButton onClick={() => setDialog("cleanup")}>
              <Brush size={16} />
              清理播放缓存
            </GlassButton>
          )
        }
      />
      {scope.error && (
        <InfoCallout tone="warning">
          未能加载书库。
          <button className="underline" onClick={scope.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {scope.loading && !scope.libraries.length && <ScanLoading />}
      {!scope.error && (manageable.length > 0 || (profile?.administrator && !scope.loading)) && (
        <ScanSettings
          options={manageable}
          onReload={scope.reload}
          onSaved={(id, changes) =>
            scope.setLibraries((previous) =>
              previous.map((lib) => (id === lib.library_id ? { ...lib, ...changes } : lib)),
            )
          }
        />
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="font-semibold">
          {manageable.length || profile?.administrator ? "任务记录" : "最近任务"}
        </h2>
        <div className="flex flex-wrap gap-1">
          <RemoveRecords
            label="清理任务记录"
            text="清理"
            title="清理已结束的任务记录"
            disabled={!!error || loading || jobActive(filter) || !data}
            cleanup={{
              path: "/jobs/history/cleanup",
              scope: {
                hide_unchanged: !includeQuiet,
                ...(type && { type }),
                ...(filter && { state: filter }),
                ...(libraryId && { library_id: libraryId }),
              },
            }}
            onRemoved={() => afterRemoval(true)}
          >
            从我的列表移除当前筛选范围内已结束的记录，包括已延后的扫描和其他页的记录。
            不会停止运行中的任务，也不会清理书目、音频或播放缓存。仍可按编号查询详情。
          </RemoveRecords>
          <GlassButton
            size="sm"
            variant={filterCount ? "tinted" : "subtle"}
            aria-expanded={filters}
            onClick={() => setFilters(!filters)}
          >
            <SlidersHorizontal size={15} />
            筛选{filterCount ? " · " + filterCount : ""}
          </GlassButton>
          <RefreshButton
            failed={!!(error || scope.error)}
            variant="ghost"
            size="icon"
            aria-label="刷新任务"
            onClick={() => {
              reload();
              scope.reload();
            }}
            loading={loading || scope.loading}
          />
        </div>
      </div>
      {canHide && (
        <div className="-mt-3 flex flex-wrap items-center justify-between gap-2">
          <GlassSwitch
            label="显示无变化的自动扫描"
            checked={includeQuiet}
            disabled={!manageable.length}
            onChange={(v) => setFilter("history", v ? "all" : "")}
          />
        </div>
      )}
      {active && (
        <p role="status" className="text-xs text-[var(--ink-muted)]">
          有任务在进行中，列表每 8 秒自动更新。
        </p>
      )}
      {filters && (
        <GlassCard className="job-filters">
          <GlassSelect
            label="任务类型"
            value={type}
            onChange={(event) => setFilter("type", event.target.value)}
          >
            <option value="">全部类型</option>
            {Object.entries(jobKinds).map(([key, title]) => (
              <option key={key} value={key}>
                {title}
              </option>
            ))}
          </GlassSelect>
          <GlassSelect
            label="任务状态"
            value={filter}
            onChange={(event) => setFilter("state", event.target.value)}
          >
            <option value="">全部状态</option>
            {states.map((key) => (
              <option key={key} value={key}>
                {jobStates[key]}
              </option>
            ))}
          </GlassSelect>
          {(scope.libraries.length > 1 || libraryId) && (
            <GlassSelect
              label="所在书库"
              value={libraryId}
              onChange={(event) => setFilter("scope", event.target.value)}
            >
              <option value="">全部书库</option>
              {scope.libraries.map((lib) => (
                <option key={lib.library_id} value={lib.library_id}>
                  {lib.name}
                </option>
              ))}
              {!!libraryId && !scope.libraries.some((lib) => lib.library_id === libraryId) && (
                <option value={libraryId}>所选书库</option>
              )}
            </GlassSelect>
          )}
          <div className="flex flex-wrap gap-2">
            <GlassButton onClick={() => setDialog("find")}>
              <Search size={16} />按 ID 查找
            </GlassButton>
            {!!filterCount && (
              <GlassButton
                onClick={() => {
                  const next = new URLSearchParams(search);
                  for (const k of ["type", "state", "scope", "page"]) next.delete(k);
                  setSearch(next, { replace: true });
                }}
              >
                重置
              </GlassButton>
            )}
          </div>
        </GlassCard>
      )}
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {loading && !data && <PageLoading />}
      {data &&
        (rows.length === 0 ? (
          <GlassCard className="text-center text-sm text-[var(--ink-muted)]">
            {filterCount ? "当前筛选条件下没有任务" : "暂时没有任务"}
            {canHide && !includeQuiet && (
              <p className="mt-2 text-xs">无变化的自动扫描已收起，可通过上方开关查看。</p>
            )}
          </GlassCard>
        ) : (
          <GlassCard padding="none" className="overflow-hidden">
            <ul className="divide-y divide-[var(--glass-border-subtle)]">
              {rows.map((job) => {
                const library = scope.libraries.find((lib) => lib.library_id === job.library_id);
                return (
                  <li className="record-line" key={job.job_id}>
                    <button type="button" className="job-entry" onClick={() => showJob(job.job_id)}>
                      <span className="min-w-0">
                        <strong className="block font-semibold">{jobTitle(job)}</strong>
                        <span
                          className="mt-1 block truncate text-xs text-[var(--ink-muted)]"
                          title={library?.name}
                        >
                          {library?.name || (job.library_id ? job.library_id : "全站")} ·{" "}
                          {job.job_id.slice(0, 8)}
                        </span>
                      </span>
                      <span>
                        <JobStatus job={job} />
                      </span>
                      <span className="tabular-nums text-[var(--ink-secondary)]">
                        {jobProgressLabel(job)}
                      </span>
                      <span className="text-xs text-[var(--ink-muted)]">
                        {formatShortDateTime(job.submitted_at)}
                      </span>
                      <ArrowUpRight size={17} className="text-[var(--accent)]" />
                    </button>
                    {["succeeded", "failed", "cancelled", "deferred"].includes(job.state) && (
                      <RemoveRecords
                        label={"删除任务记录 " + jobTitle(job) + " " + job.job_id.slice(0, 8)}
                        title="删除任务记录"
                        remove={() => accountRequest("/jobs/" + job.job_id + "/history", "DELETE")}
                        onRemoved={() => afterRemoval()}
                      >
                        从我的任务列表移除「{jobTitle(job)}」#{job.job_id.slice(0, 8)}？
                        书目和音频保留，其他账号不受影响。仍可按编号查询详情。
                      </RemoveRecords>
                    )}
                  </li>
                );
              })}
            </ul>
          </GlassCard>
        ))}
      <CursorPager data={data} busy={loading} />
      {dialog === "cleanup" && profile?.administrator && (
        <Cleanup close={() => setDialog(null)} onJob={showJob} />
      )}
      <GlassModal open={dialog === "find"} onClose={() => setDialog(null)} title="按 ID 查找任务" size="sm">
        <form
          className="space-y-4"
          onSubmit={(event) => {
            event.preventDefault();
            showJob(input.trim());
          }}
        >
          <GlassInput
            label="任务 ID"
            value={input}
            onChange={(event) => setInput(event.target.value)}
            placeholder="粘贴完整任务编号"
            required
          />
          <GlassButton variant="tinted" type="submit">
            查找任务
          </GlassButton>
        </form>
      </GlassModal>
      {current && UUID_RE.test(current) && (
        <JobInspector
          id={current}
          key={current}
          libraries={scope.libraries}
          close={() => showJob()}
          onJob={showJob}
        />
      )}
    </div>
  );
}
