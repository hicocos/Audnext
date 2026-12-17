import type { AdminOverview, ListeningReport, ListeningTotals } from "./types";

export type Metric = keyof ListeningTotals;
export type Volume = AdminOverview["space"][string];

export function percentUsed({ state, total_bytes: total, available_bytes: free }: Volume) {
  if (state !== "measured" || !total || total < 0 || free == null || free < 0) return null;
  return Math.max(0, Math.min(100, 100 - (free / total) * 100));
}

export function queueCounts(rows: AdminOverview["queues"]) {
  const count = (states: string[]) =>
    rows.reduce((sum, row) => sum + (states.includes(row.state) ? row.count : 0), 0);
  return {
    active: count(["running", "cancel_requested"]),
    waiting: count(["queued", "retry_wait"]),
    failed: count(["failed"]),
  };
}

// Partition the catalog by mutually exclusive states. File and playback
// problems can overlap with these states and belong in the work list.
export function inventory(content: AdminOverview["content"]) {
  const { total, playable, without_audio, hidden } = content;
  return [
    { label: "可收听", count: playable, key: "playable" },
    { label: "暂无音频", count: without_audio, key: "unrecorded" },
    {
      label: "音频不可用",
      count: Math.max(0, total - playable - without_audio - hidden),
      key: "unavailable",
    },
    { label: "未公开", count: hidden, key: "hidden" },
  ].filter((part) => part.count || part.key === "playable");
}

export function durationValue(ms: number) {
  if (ms > 0 && ms < 1000) return { value: "<1", unit: "秒" };
  const unit = ms >= 3_600_000 ? "小时" : ms >= 60_000 || ms === 0 ? "分钟" : "秒";
  const divisor = unit === "小时" ? 3_600_000 : unit === "分钟" ? 60_000 : 1000;
  const value = (ms / divisor).toLocaleString("zh-CN", { maximumFractionDigits: ms / divisor < 100 ? 1 : 0 });
  return { value, unit };
}

export function axisScale(metric: Metric, max: number) {
  const [unit, divisor] =
    metric === "listened_ms"
      ? max >= 3_600_000
        ? ["小时", 3_600_000]
        : max >= 60_000
          ? ["分", 60_000]
          : ["秒", 1000]
      : [metric === "listeners" ? "人" : "本", 1];
  const half = max / (divisor * 2);
  const magnitude = 10 ** Math.floor(Math.log10(half || 1));
  const step = Math.max(divisor === 1 ? 1 : 0.1, Math.ceil(half / magnitude) * magnitude);
  return { unit, max: 2 * step * divisor, step };
}

// Keep dates readable at phone widths, including short partial days.
export function tickIndices(length: number, limit: number) {
  const count = Math.min(length, limit);
  return Array.from({ length: count }, (_, n) =>
    count <= 1 ? 0 : Math.round((n * (length - 1)) / (count - 1)),
  );
}

/** Percent change from the same local time in the previous window. */
export function periodChange(value: number, previous: number) {
  if (value === previous) return { text: "持平", direction: "flat" };
  if (!previous) return { text: "新增", direction: "up" };
  const direction = value > previous ? "up" : "down";
  const delta = (Math.abs(value - previous) / previous) * 100;
  const amount =
    delta < 0.1
      ? "<0.1"
      : delta > 9999
        ? ">9999"
        : delta.toLocaleString("zh-CN", { maximumFractionDigits: 1 });
  return { text: amount + "%", direction };
}

// The date is a local calendar label. Advance in UTC to avoid daylight-saving shifts.
export function listeningCsv(report: ListeningReport) {
  const day = Date.parse(report.start_date + "T00:00:00Z");
  const zone = /^[A-Za-z][A-Za-z0-9_+./-]*$/.test(report.time_zone) ? report.time_zone : "";
  const row = (label: string, totals: ListeningTotals, period: string) =>
    [label, zone, totals.listened_ms / 1000, totals.listeners, totals.books, period].join(",");
  const details = (series: ListeningReport["series"], prior: boolean) =>
    series.map((point, index) => {
      const hourly = report.days === 1;
      const offset = (hourly ? 0 : index) - (prior ? report.days : 0);
      const date = Number.isFinite(day)
        ? new Date(day + offset * 86400000).toISOString().slice(0, 10)
        : /^\d{2}\/\d{2}$/.test(point.label)
          ? point.label
          : "";
      const label = hourly ? (date + " " + String(index).padStart(2, "0") + ":00").trim() : date;
      return row(label, point, prior ? "上期" : "本期");
    });
  const rows = details(report.series, false);
  rows.push(row("本期合计（人数与书目去重）", report.totals, "本期"));
  if (report.previous_series?.length === report.series.length)
    rows.push(...details(report.previous_series, true));
  if (report.previous) rows.push(row("上期同期合计（人数与书目去重）", report.previous, "上期"));
  return (
    "\ufeff日期与时段,时区,收听时长（秒）,听众（人）,收听书目（本）,周期\r\n" + rows.join("\r\n") + "\r\n"
  );
}
