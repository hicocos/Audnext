import { useState } from "react";
import { Link } from "react-router";
import {
  ArrowDownRight,
  ArrowUpRight,
  ChartColumn,
  ChartLine,
  ChevronRight,
  Headphones,
  Info,
  Table2,
} from "lucide-react";
import { GlassModal, GlassTabs, InfoCallout } from "@/components/glass";
import { formatFullDateTime, formatPoints } from "@/lib/format";
import { durationValue, periodChange, type Metric } from "@/lib/overview";
import type { ListeningReport } from "@/lib/types";

import { ListeningPlot, metrics } from "@/components/listening/ListeningPlot";
import { ListeningTable } from "./ListeningTable";

export const periods = [
  { value: "1", label: "今天" },
  { value: "7", label: "近 7 天" },
  { value: "30", label: "近 30 天" },
] as const;
export type Period = (typeof periods)[number]["value"];

function Ranking({ report }: { report: ListeningReport }) {
  return (
    <div className="listening-ranking">
      <div className="desk-heading">
        <h3>收听排行</h3>
        <span>按时长排序</span>
      </div>
      <ol>
        {report.top.map((entry, index) => {
          const time = durationValue(entry.listened_ms);
          return (
            <li key={entry.item_id}>
              <Link to={"/admin/catalog?library=" + entry.library_id + "&item=" + entry.item_id}>
                <span aria-hidden="true">{index + 1}</span>
                <span className="rank-title">
                  <span className="truncate" title={entry.title}>
                    {entry.title}
                  </span>
                  <span className="rank-track" aria-hidden="true">
                    <i style={{ width: (100 * entry.listened_ms) / Math.max(1, report.top[0].listened_ms) + "%" }} />
                  </span>
                </span>
                <span className="rank-figure">
                  {time.value} {time.unit}
                  <small>{formatPoints(entry.listeners)} 人收听</small>
                </span>
                <ChevronRight size={14} />
              </Link>
            </li>
          );
        })}
      </ol>
    </div>
  );
}

function Comparison({ previous, value }: { previous: number; value: number }) {
  const { direction, text } = periodChange(value, previous);
  return (
    <small className="stat-delta" data-direction={direction}>
      <span className="sr-only">
        与上期同期相比，{previous > 0 && (direction === "up" ? "增加" : direction === "down" ? "减少" : "")}
      </span>
      {direction === "up" && <ArrowUpRight size={14} aria-hidden="true" />}
      {direction === "down" && <ArrowDownRight size={14} aria-hidden="true" />}
      {text}
    </small>
  );
}

export function Listening({
  period,
  setPeriod,
  report,
  error,
  reload,
  hasAudio,
}: {
  period: Period;
  setPeriod: (period: Period) => void;
  report?: ListeningReport;
  error?: string;
  reload: () => void;
  hasAudio: boolean;
}) {
  const [metric, setMetric] = useState<Metric>("listened_ms");
  const [info, setInfo] = useState(false);
  const [table, showTable] = useState(false);
  const [bars, showBars] = useState(false);
  const [compare, setCompare] = useState(false);
  const pending = !report && !error;
  return (
    <section className="desk-panel listening-panel" data-populated={pending || !!report?.top.length || undefined}>
      <div className="listening-main">
        <div className="desk-heading">
          <h2>
            收听趋势
            <button
              type="button"
              className="desk-info"
              aria-label="收听统计说明"
              onClick={() => setInfo(true)}
            >
              <Info size={15} />
            </button>
          </h2>
          <GlassTabs
            items={[...periods]}
            size="sm"
            value={period}
            onChange={setPeriod}
            ariaLabel="统计时段"
          />
        </div>
        {error && (
          <InfoCallout tone="warning" title={report ? "刷新失败，仍显示上次统计" : "收听统计加载失败"}>
            {error}{" "}
            <button type="button" className="underline" onClick={reload}>
              重试
            </button>
          </InfoCallout>
        )}
        {pending && (
          <div role="status">
            <div className="metric-options" aria-hidden="true">
              {metrics.map((item) => (
                <button key={item.key} type="button" disabled>
                  <span className="metric-name">{item.label}</span>
                  <span className="metric-value"><strong>—</strong></span>
                  <small className="stat-delta">—</small>
                </button>
              ))}
            </div>
            <div className="listening-plot">
              <div className="plot-track grid place-content-center">正在读取收听记录…</div>
            </div>
            <div className="plot-actions" aria-hidden="true">
              <span className="min-h-[var(--tap-dense)]" />
            </div>
          </div>
        )}
        {report &&
          (report.totals.listeners || report.previous?.listeners ? (
            <>
              <div className="metric-options" role="group" aria-label="趋势指标">
                {metrics.map((item) => {
                  const { value, unit } =
                    item.key === "listened_ms"
                      ? durationValue(report.totals.listened_ms)
                      : { value: formatPoints(report.totals[item.key]), unit: item.unit };
                  return (
                    <button
                      key={item.key}
                      aria-pressed={metric === item.key}
                      onClick={() => setMetric(item.key)}
                    >
                      <span className="metric-name">{item.label}</span>
                      <span className="metric-value">
                        <strong>{value}</strong> {unit}
                      </span>
                      {report.previous && (
                        <Comparison previous={report.previous[item.key]} value={report.totals[item.key]} />
                      )}
                    </button>
                  );
                })}
              </div>
              <ListeningPlot
                key={period + metric}
                report={report}
                metric={metric}
                mode={bars ? "bars" : "line"}
                compare={compare}
              />
              <div className="plot-actions">
                {report.previous_series?.length === report.series.length ? (
                  <button
                    className="compare-series"
                    type="button"
                    aria-pressed={compare}
                    onClick={() => setCompare(!compare)}
                  >
                    <i aria-hidden="true" data-bars={bars || report.series.length === 1 || undefined} />
                    {report.days === 1 ? "对比昨天" : "对比前 " + report.days + " 天"}
                  </button>
                ) : (
                  <span>
                    {report.previous &&
                      (report.days === 1 ? "对比昨天同时段" : "对比前 " + report.days + " 天同期")}
                  </span>
                )}
                {report.series.length > 1 && (
                  <button
                    type="button"
                    aria-label={bars ? "切换为折线图" : "切换为柱状图"}
                    title={bars ? "切换为折线图" : "切换为柱状图"}
                    onClick={() => showBars(!bars)}
                  >
                    {bars ? <ChartLine size={17} /> : <ChartColumn size={17} />}
                  </button>
                )}
                <button type="button" aria-label="查看收听明细" onClick={() => showTable(true)}>
                  <Table2 size={16} />
                  明细
                </button>
              </div>
            </>
          ) : (
            <div className="listening-empty">
              <Headphones size={27} strokeWidth={1.6} />
              <strong>这段时间还没有收听记录</strong>
              {hasAudio ? (
                <span>读者同步播放进度后，收听趋势和排行会显示在这里。</span>
              ) : (
                <Link to="/admin/jobs">
                  去添加音频 <ChevronRight size={14} />
                </Link>
              )}
            </div>
          ))}
      </div>
      {pending && (
        <div className="listening-ranking" aria-hidden="true">
          <div className="desk-heading"><h3>收听排行</h3></div>
          <div className="h-16 animate-pulse rounded-lg bg-[var(--glass-bg-subtle)]" />
        </div>
      )}
      {!!report?.top.length && <Ranking report={report} />}
      {report && table && <ListeningTable report={report} close={() => showTable(false)} />}
      <GlassModal open={info} title="收听统计说明" onClose={() => setInfo(false)}>
        <div className="desk-explanation">
          <p>
            仅统计你管理的书目，按播放记录同步成功的时间归入对应日期。今天按小时展示，近 7 天和近 30
            天都包含今天。变化幅度与上一个周期的同一时刻相比。上期为零、本期有记录时显示“新增”。
          </p>
          <p>
            同一账号在所选时段内只计一名听众，同一本书只计一次。不同设备的收听时长会累加。排行展示累计收听时间最长的五本书。
          </p>
          <p>开启对比后，上期数据用虚线或右侧的斜纹柱表示。轻触图表或用左右方向键可查看各时段的数值。</p>
          {report && (
            <p>
              时区 {report.time_zone}，更新于 {formatFullDateTime(report.as_of)}。
            </p>
          )}
        </div>
      </GlassModal>
    </section>
  );
}
