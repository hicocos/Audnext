import type { OpItem, OpLibrary } from "./types";

export const statusLabels: Record<string, string> = {
  ready: "待审核",
  pending: "待处理",
  published: "已发布",
  hidden: "已隐藏",
  removed: "已移出书库",
  available: "媒体可用",
  processing: "处理中",
  invalid: "文件无效",
  missing: "源文件缺失",
  root_offline: "来源离线",
  playback_unavailable: "播放故障",
  snapshot_unverified: "历史媒体待核验",
  online: "在线",
  offline: "离线",
  reachable: "来源可达",
  unreachable: "来源不可达",
  complete: "已完整扫描",
  partial: "部分扫描",
  interrupted: "扫描中断",
  unknown: "暂无记录",
};

// The operations API accepts publication states and these five fault states only.
export const filterStatuses = [
  "published",
  "ready",
  "pending",
  "hidden",
  "removed",
  "invalid",
  "missing",
  "root_offline",
  "playback_unavailable",
  "snapshot_unverified",
];

export function itemHealth(book: OpItem) {
  if (book.health === "available" && book.has_audio === false) return "暂无录音";
  if (book.health === "processing" && !book.media_version_id && !book.scan_state) return "暂无录音";
  return statusLabels[book.health] || book.health;
}

export const fieldLabels: Record<string, string> = {
  title: "书名",
  authors: "作者",
  narrators: "演播者",
  series: "系列",
  description: "简介",
  tags: "标签",
  aliases: "别名",
};

export function fieldText(value: OpItem["fields"][string] | undefined, separator = "、") {
  return Array.isArray(value) ? value.join(separator) : (value ?? "");
}

export function chooseLibrary(libraries: OpLibrary[], requested: string) {
  return (
    libraries.find((lib) => lib.library_id === requested) ??
    libraries.find((lib) => lib.item_count && lib.availability === "online") ??
    libraries.find((lib) => lib.item_count) ??
    libraries.find((lib) => lib.availability === "online") ??
    libraries.find((lib) => lib.root_count) ??
    libraries[0]
  );
}
