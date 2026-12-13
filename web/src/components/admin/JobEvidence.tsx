import { Diagnostic } from "@/components/admin/Diagnostic";
import { useState } from "react";
import { useAccountData } from "@/hooks/useAccountData";
import { jobStates } from "@/lib/admin";
import { formatShortDateTime } from "@/lib/format";
import type { Job, JobAttempt, Page, ScanDiagnostics } from "@/lib/types";
import { GlassButton, InfoCallout } from "@/components/glass";

function PageControls({
  trail,
  setTrail,
  next,
  busy,
}: {
  trail: string[];
  setTrail: (trail: string[]) => void;
  next?: string | null;
  busy: boolean;
}) {
  if (trail.length === 0 && !next) return null;
  return (
    <div className="flex flex-wrap gap-2">
      <GlassButton size="sm" disabled={busy || !trail.length} onClick={() => setTrail(trail.slice(0, -1))}>
        上一页
      </GlassButton>
      <GlassButton size="sm" disabled={busy || !next} onClick={() => next && setTrail([...trail, next])}>
        下一页
      </GlassButton>
    </div>
  );
}

function RootFiles({ root, base }: { root: ScanDiagnostics; base: string }) {
  const [offset, setOffset] = useState(0);
  const files = useAccountData<ScanDiagnostics[]>(
    offset ? base + "&root_id=" + root.root_id + "&file_after=" + offset : null,
  );
  const data = offset ? files.data?.[0] : root;
  return (
    <div className="space-y-2 rounded-xl bg-[var(--glass-bg-subtle)] p-3 text-xs leading-relaxed">
      <div className="break-all font-medium">
        {jobStates[root.coverage] || "未确认覆盖范围"} · 目录 {root.root_id}
      </div>
      <p>
        枚举 {root.walked_entries} 条 · 分 {root.inventory_slices} 批 · 复用 {root.reused_entries} 条 ·
        峰值缓冲 {root.enumeration_buffer_peak}
      </p>
      {files.error && (
        <InfoCallout tone="warning">
          {files.error}{" "}
          <button type="button" className="underline" onClick={files.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {files.loading && <p>正在读取文件…</p>}
      {data &&
        (data.files.length ? (
          <ul className="space-y-2">
            {data.files.map((file, i) => (
              <li key={i} className="break-all">
                {offset + i + 1}. {file.path}{" "}
                <div className="text-[var(--warning)]">
                  {file.code ? <Diagnostic code={file.code} /> : jobStates[file.state] || "待处理"}
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-[var(--ink-muted)]">本页未记录异常文件</p>
        ))}
      <div className="flex flex-wrap gap-2">
        {offset > 0 && (
          <GlassButton size="sm" onClick={() => setOffset(Math.max(0, offset - 50))}>
            上一页文件
          </GlassButton>
        )}
        {data?.next_file_after != null && (
          <GlassButton size="sm" onClick={() => setOffset(data.next_file_after!)}>
            下一页文件
          </GlassButton>
        )}
      </div>
    </div>
  );
}

function Diagnostics({ path, generation }: { path: string; generation: number }) {
  const [trail, setTrail] = useState<string[]>([]);
  const base = path + "/diagnostics?generation=" + generation;
  const roots = useAccountData<ScanDiagnostics[]>(base + (trail.length ? "&after=" + trail.at(-1) : ""));
  const last = roots.data?.at(-1);
  return (
    <div className="space-y-3">
      <h3 className="text-sm font-semibold">第 {generation} 次扫描的目录与文件</h3>
      {roots.loading && <p>读取诊断中…</p>}
      {roots.error && (
        <InfoCallout tone="warning">
          {roots.error}{" "}
          <button type="button" onClick={roots.reload} className="underline">
            重试
          </button>
        </InfoCallout>
      )}
      {roots.data?.length === 0 && <p className="text-xs text-[var(--ink-muted)]">暂无扫描记录。</p>}
      {roots.data?.map((root) => (
        <RootFiles root={root} base={base} key={root.root_id} />
      ))}
      <PageControls
        trail={trail}
        setTrail={setTrail}
        next={last?.more_roots ? last.root_id : null}
        busy={roots.loading}
      />
    </div>
  );
}

export function JobEvidence({ job }: { job: Job }) {
  const path = "/jobs/" + job.job_id;
  const [generation, setGeneration] = useState(job.generation);
  const [trail, setTrail] = useState<string[]>([]);
  const attempts = useAccountData<Page<JobAttempt>>(
    path + "/attempts?limit=20" + (trail.length ? "&cursor=" + encodeURIComponent(trail.at(-1)!) : ""),
  );
  return (
    <div className="space-y-3">
      <h3 className="text-sm font-semibold">执行记录</h3>
      {attempts.loading && <p>读取记录中…</p>}
      {attempts.error && (
        <InfoCallout tone="warning">
          {attempts.error}{" "}
          <button type="button" className="underline" onClick={attempts.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {attempts.data?.items.length === 0 && <p className="text-xs text-[var(--ink-muted)]">暂无执行记录。</p>}
      {attempts.data?.items.map((attempt) => (
        <div
          key={attempt.generation}
          className="flex flex-wrap items-center justify-between gap-2 text-xs leading-relaxed"
        >
          <div>
            <p>
              第 {attempt.generation} 次 ·{" "}
              {attempt.outcome ? jobStates[attempt.outcome] || "执行已结束" : "进行中"}
            </p>
            <Diagnostic code={attempt.error_code} />
            <p className="text-[var(--ink-muted)]">
              {formatShortDateTime(attempt.started_at)} · 子进程
              {attempt.processes_reaped ? "已回收" : "等待回收"}
            </p>
          </div>
          {job.type === "scan" && (
            <GlassButton
              size="sm"
              variant={generation === attempt.generation ? "tinted" : "subtle"}
              onClick={() => setGeneration(attempt.generation)}
            >
              查看诊断
            </GlassButton>
          )}
        </div>
      ))}
      <PageControls
        trail={trail}
        setTrail={setTrail}
        next={attempts.data?.next_cursor}
        busy={attempts.loading}
      />
      {job.type === "scan" && generation > 0 && (
        <Diagnostics path={path} generation={generation} key={generation} />
      )}
    </div>
  );
}
