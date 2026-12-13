import { useState } from "react";
import { Download } from "lucide-react";
import { GlassButton, GlassModal, GlassTabs } from "@/components/glass";
import { formatClock, formatFullDateTime, formatMediaDuration, formatPoints } from "@/lib/format";
import { listeningCsv } from "@/lib/overview";
import type { ListeningReport, ListeningTotals } from "@/lib/types";

function download(report: ListeningReport) {
  const blob = new Blob([listeningCsv(report)], { type: "text/csv;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = `收听统计-${report.start_date ?? report.as_of.slice(0, 10)}-${report.days}天.csv`;
  document.body.append(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 60000);
}

function Row({ label, data }: { label: string; data: ListeningTotals }) {
  return (
    <tr>
      <th scope="row">{label}</th>
      <td>
        <span aria-hidden="true">
          {data.listened_ms && data.listened_ms < 1000 ? "<1 秒" : formatClock(data.listened_ms)}
        </span>
        <span className="sr-only">{formatMediaDuration(data.listened_ms)}</span>
      </td>
      <td>{formatPoints(data.listeners)}</td>
      <td>{formatPoints(data.books)}</td>
    </tr>
  );
}

export function ListeningTable({ report, close }: { report: ListeningReport; close: () => void }) {
  const [period, setPeriod] = useState<"current" | "previous">("current");
  const prior = report.previous_series?.length === report.series.length ? report.previous_series : undefined;
  const current = period === "current" || !prior;
  return (
    <GlassModal
      open
      title="收听明细"
      subtitle={(report.days === 1 ? "今天" : "近 " + report.days + " 天") + " · " + report.time_zone}
      onClose={close}
      footer={
        <GlassButton variant="tinted" onClick={() => download(report)}>
          <Download size={17} />
          导出 CSV
        </GlassButton>
      }
    >
      {prior && (
        <GlassTabs<"current" | "previous">
          ariaLabel="明细时段"
          className="w-full mb-3"
          value={period}
          onChange={setPeriod}
          items={[
            { value: "current", label: report.days === 1 ? "今天" : "近 " + report.days + " 天" },
            { value: "previous", label: report.days === 1 ? "昨天" : "前 " + report.days + " 天" },
          ]}
        />
      )}
      <table className="listening-table">
        <caption className="sr-only">{current ? "本期" : "上期"}按同步时间统计收听数据</caption>
        <thead>
          <tr>
            <th scope="col">{report.days === 1 ? "时段" : "日期"}</th>
            <th scope="col">收听时长</th>
            <th scope="col">听众</th>
            <th scope="col">书目</th>
          </tr>
        </thead>
        <tbody>
          {(current ? report.series : prior).map((point) => (
            <Row key={point.label} label={point.label} data={point} />
          ))}
        </tbody>
        <tfoot data-period={period}>
          <Row label="本期" data={report.totals} />
          {report.previous && <Row label="上期" data={report.previous} />}
        </tfoot>
      </table>
      <p className="mt-4 text-sm leading-6 text-[var(--ink-muted)]">
        本期截至 {formatFullDateTime(report.as_of)}。
        {report.previous_as_of && <>上期截至 {formatFullDateTime(report.previous_as_of)}。</>}
        每期的听众和书目分别去重。{prior && "导出包含两期明细。"}
      </p>
    </GlassModal>
  );
}
