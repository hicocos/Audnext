import { formatClock } from "./format.ts";
import { collectLibraries, readLibraries } from "./libraries.ts";
import type { AccountRequestFn, Job, OpLibrary } from "./types";

/** Library selects need the complete set of grant targets. Administration uses
 * an opaque cursor, while the operations endpoints use a UUID anchor. */
export function adminLibraries(request: AccountRequestFn, signal?: AbortSignal) {
  return readLibraries(request, "/admin/libraries", signal);
}

export function operationLibraries(request: AccountRequestFn, signal?: AbortSignal) {
  return collectLibraries(async (after) => {
    const rows = await request<OpLibrary[]>(
      "/operations/libraries" + (after ? "?after=" + encodeURIComponent(after) : ""),
      "GET",
      undefined,
      undefined,
      signal,
    );
    return { items: rows, next_cursor: rows.length < 100 ? null : rows.at(-1)!.library_id };
  });
}

export const jobKinds: Record<string, string> = {
  scan: "书库扫描",
  catalog_batch: "批量标签",
  prebuild: "媒体预生成",
  on_demand: "按需转换",
  cleanup: "缓存清理",
};
export function jobTitle(job: Job) {
  if (job.automatic && job.local_count) return job.unchanged ? "局部扫描 · 无变化" : "自动局部扫描";
  if (job.automatic) return job.unchanged ? "自动扫描 · 无变化" : "自动扫描";
  return jobKinds[job.type] || job.type;
}
export const jobStates: Record<string, string> = {
  queued: "排队中",
  running: "执行中",
  succeeded: "已完成",
  failed: "失败",
  retry_wait: "等待重试",
  deferred: "已延后",
  cancelled: "已取消",
  cancel_requested: "正在取消",
  saved: "已保存",
  revision_conflict: "版本冲突，需重新预览",
  authorization_changed: "权限已变更",
  complete: "完整覆盖",
  interrupted: "未完整覆盖",
  expired: "执行超时",
  offline: "目录离线",
  pending: "等待检查",
  invalid: "文件无效",
  missing: "文件缺失",
  available: "可用",
};

export function jobActive(state: string) {
  return ["queued", "running", "retry_wait", "cancel_requested"].includes(state);
}

export function jobNeedsRefresh(job: Job) {
  return jobActive(job.state) || (!!job.retry && jobActive(job.retry.state));
}

export function jobProgressLabel(job: Job) {
  if (job.state === "deferred") return job.newest_error_code === "SCAN_RECONCILE_REQUIRED" ? "已转为完整核对" : "扫描时文件有变动";
  const scan = job.type === "scan" && !job.target_id && job.scan_counts;
  if (scan && !scan.enumerated) {
    if (job.state === "running") return "正在遍历目录…";
    if (job.state === "failed" && scan.walked_entries && !scan.probe_calls)
      return "已遍历 " + scan.walked_entries.toLocaleString("zh-CN") + " 项";
  }
  return jobProgress(job.progress);
}

export function jobProgress({
  processed,
  total,
  unit,
}: {
  processed: number;
  total: number | null;
  unit: string;
}) {
  const format = (n: number) => (unit === "milliseconds" ? formatClock(n) : n.toLocaleString("zh-CN"));
  const suffix = unit === "milliseconds" ? "" : unit === "items" ? " 本" : " 个文件";
  return format(processed) + (total == null ? "" : " / " + format(total)) + suffix;
}
