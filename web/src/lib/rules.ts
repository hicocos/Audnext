import type { AdminRules } from "./types";

export const quotas = [
  { field: "device_limit", label: "每人设备上限", min: 1, max: 100, unit: "台" },
  { field: "playback_limit", label: "每人同时播放上限", min: 1, max: 100, unit: "个会话" },
  { field: "download_limit", label: "每人同时下载上限", min: 1, max: 20, unit: "项" },
  { field: "download_seconds", label: "下载名额保留时间", min: 10, max: 1800, unit: "秒" },
  { field: "scan_queue", label: "扫描队列上限", min: 1, max: 1000, unit: "项" },
  { field: "transcode_queue", label: "转码队列上限", min: 1, max: 1000, unit: "项" },
  { field: "sync_batch", label: "每次同步上限", min: 1, max: 100, unit: "条记录" },
  { field: "admin_batch", label: "管理批次上限", min: 1, max: 50, unit: "项" },
] as const;

export const ruleLabels: Partial<Record<keyof AdminRules, string>> = {
  name: "站点名称",
  contact: "联系方式",
  help: "帮助说明",
  announcement: "全站公告",
  registration: "注册模式",
  maintenance: "维护模式",
  scanner_parse_subtitle: "从书名目录拆分副标题",
  default_group_id: "默认授权角色组",
};

const keys = Object.keys(ruleLabels) as (keyof AdminRules)[];
export function changes(base: AdminRules, draft: AdminRules) {
  return keys.filter((key) => base[key] !== draft[key]);
}

/** A save may race another operator. Carry over our edits only. A value
 * changed on both sides must be resolved by the operator before resubmission. */
export function reconcileRules(base: AdminRules, draft: AdminRules, latest: AdminRules) {
  const local = changes(base, draft);
  const conflicts = local.filter((key) => latest[key] !== base[key] && draft[key] !== latest[key]);
  const merged: AdminRules = {
    ...latest,
    ...Object.fromEntries(local.map((key) => [key, draft[key]])),
  };
  return { merged, conflicts };
}
