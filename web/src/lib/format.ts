import type { MembershipTerm } from "./types";

const monthDayFmt = new Intl.DateTimeFormat("zh-CN", { month: "long", day: "numeric" });
const termDateFmt = new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "short" });
const fullDateFmt = new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "medium" });
const pointsFmt = new Intl.NumberFormat("zh-CN");

export const UUID_RE = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;
export const INVITE_CODE_RE = /^(?:[2-9A-HJ-NP-Z]{12}|[2-9A-HJ-NP-Z]{10}|[A-Za-z0-9_-]{43})$/i;

/** Preserve old, case-sensitive secrets verbatim. Only a short code may be
 * regrouped. Never silently turn a malformed optional code into an open signup. */
export function normalizeInvite(raw: string, origin: string) {
  let input = raw.trim();
  if (/^https?:\/\//i.test(input)) {
    try {
      const url = new URL(input);
      if (
        url.origin !== origin ||
        !/^\/app\/?$/.test(url.pathname) ||
        url.username ||
        url.password ||
        url.search ||
        !url.hash.startsWith("#invite=")
      )
        return input;
      const code = decodeURIComponent(url.hash.slice(8));
      if (!code.trim()) return input;
      input = code.trim();
    } catch {
      return input;
    }
  }
  if (input.length === 43) return input;
  const compact = input.replace(/[\s-]/g, "");
  return /^(?:[2-9A-HJ-NP-Z]{12}|[2-9A-HJ-NP-Z]{10})$/i.test(compact) ? compact.toUpperCase() : input;
}

export function inviteDisplay(code: string) {
  if (/^[2-9A-HJ-NP-Z]{12}$/i.test(code)) return code.slice(0, 4) + "-" + code.slice(4, 8) + "-" + code.slice(8);
  return /^[2-9A-HJ-NP-Z]{10}$/i.test(code) ? code.slice(0, 5) + "-" + code.slice(5) : code;
}
export const QUEUE_COLLECTION_ID = "00000000-0000-0000-0000-000000000000";

export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined) return "时长未知";
  const seconds = Math.floor(ms / 1000);
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds / 60) % 60;
  const secs = seconds % 60;
  return `${hours ? `${hours} 小时 ` : ""}${minutes} 分 ${secs} 秒`;
}

export function formatMediaDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined) return "时长未知";
  return ms > 0 && ms < 1000 ? "不足 1 秒" : formatDuration(ms);
}

export function formatExactDuration(ms: number): string {
  const millis = ms % 1000;
  return millis ? `${formatDuration(ms)} ${millis} 毫秒` : formatDuration(ms);
}

export function formatClock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  const mm = Math.floor(seconds / 60) % 60;
  const ss = seconds % 60;
  const hours = Math.floor(seconds / 3600);
  return `${hours ? `${hours}:` : ""}${hours ? String(mm).padStart(2, "0") : mm}:${String(ss).padStart(2, "0")}`;
}

export function formatMonthDay(value?: string | null): string {
  if (!value) return "";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "" : monthDayFmt.format(date);
}

export function formatShortDateTime(iso?: string | null): string {
  if (!iso) return "未知";
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? "未知" : termDateFmt.format(date);
}

export function formatFullDateTime(iso?: string | null): string {
  if (!iso) return "未知";
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? "未知" : fullDateFmt.format(date);
}

export function formatTermLabel(term?: Partial<MembershipTerm> | null): string {
  return term?.membership_expires_at ? formatShortDateTime(term.membership_expires_at) : "长期";
}

export function formatPoints(value: number): string {
  return pointsFmt.format(value);
}

export function formatBytes(bytes?: number): string {
  if (bytes === undefined || !Number.isFinite(bytes)) return "—";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let size = bytes;
  let idx = 0;
  while (size >= 1024 && idx < units.length - 1) {
    size /= 1024;
    idx++;
  }
  return `${size.toFixed(size >= 100 || idx === 0 ? 0 : 1)} ${units[idx]}`;
}

export function coverSrcSet(url: string): string {
  return [120, 240, 360].map((w) => `${url}/${w} ${w}w`).join(", ");
}

export function takeCapturedInviteLink(): string | undefined {
  const fn = (window as unknown as { __audnextTakeInviteLink?: () => string | undefined })
    .__audnextTakeInviteLink;
  return fn ? fn() : undefined;
}

export const AVAILABILITY_LABELS: Record<string, string> = {
  online: "在线",
  degraded: "部分可用",
  offline: "离线",
  unknown: "状态未知",
};

export const BOOK_STATUS_LABELS: Record<string, string> = {
  available: "媒体可用",
  processing: "媒体处理中",
  invalid: "媒体损坏或无法识别",
  root_offline: "媒体存储暂时离线",
  missing: "媒体文件缺失",
  hidden: "书目已隐藏",
  unavailable: "媒体暂不可用",
  playback_unavailable: "媒体暂不可播放",
  snapshot_unverified: "历史媒体待核验",
};

export const FEEDBACK_CATEGORIES: Record<string, string> = {
  playback: "播放问题",
  metadata: "章节或元数据错误",
  dispute: "内容争议",
  general: "一般反馈",
};

export const FEEDBACK_STATES: Record<string, string> = {
  open: "待处理",
  working: "处理中",
  resolved: "已处理",
};

export const REGISTRATION_MODE_LABELS: Record<string, string> = {
  closed: "关闭注册",
  invite: "仅限邀请",
  open: "开放注册",
};
