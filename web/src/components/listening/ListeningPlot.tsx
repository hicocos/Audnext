import { useId, useState, type CSSProperties } from "react";
import { formatMediaDuration, formatPoints } from "@/lib/format";
import { axisScale, tickIndices, type Metric } from "@/lib/overview";
import type { ListeningReport } from "@/lib/types";
import "@/styles/listening.css";

export const metrics = [
  { key: "listened_ms", label: "收听时长", unit: "" },
  { key: "listeners", label: "听众", unit: "人" },
  { key: "books", label: "收听书目", unit: "本" },
] as const;

export function ListeningPlot({
  report,
  metric,
  mode = "line",
  compare = false,
}: {
  report: ListeningReport;
  metric: Metric;
  mode?: "line" | "bars";
  compare?: boolean;
}) {
  const fill = useId();
  const { series } = report;
  const [picked, pick] = useState<number | null>(null);
  if (!series.length) return <p className="text-sm text-[var(--ink-muted)]">暂无收听趋势数据</p>;
  const index = Math.min(picked ?? series.length - 1, series.length - 1);
  const current = series[index];
  const prior =
    compare && report.previous_series?.length === series.length ? report.previous_series : undefined;
  const scale = axisScale(metric, Math.max(...series.concat(prior ?? []).map((point) => point[metric])));
  const describe = (point: typeof current) =>
    point.label +
    " · " +
    (metric === "listened_ms"
      ? formatMediaDuration(point.listened_ms)
      : formatPoints(point[metric]) + " " + scale.unit);
  const caption = prior
    ? "本期 " + describe(current) + "，上期 " + describe(prior[index])
    : describe(current);
  const ticks = tickIndices(series.length, 7);
  const narrow = tickIndices(series.length, 4);
  const line = mode === "line" && series.length > 1;
  const coordinates = (values: typeof series) =>
    values.map((point, i) => ({
      x: ((i + 0.5) * 100) / series.length,
      y: 100 - (point[metric] * 100) / scale.max,
    }));
  const points = coordinates(series);
  const draw = (values: typeof points) =>
    values.map(({ x, y }, i) => (i === 0 ? "M" : "L") + x + " " + y).join(" ");
  const path = draw(points);
  return (
    <div className="listening-plot" data-mode={line ? "line" : "bars"} data-compare={!!prior || undefined}>
      <div className="plot-scale" aria-hidden="true">
        {[2, 1, 0].map((multiple) => (
          <span key={multiple}>
            {(scale.step * multiple).toLocaleString("zh-CN")}
            {multiple === 2 && scale.unit}
          </span>
        ))}
      </div>
      <div
        className="plot-track"
        onPointerLeave={(event) => {
          if (event.pointerType === "mouse" && !event.currentTarget.matches(":has(:focus-visible)"))
            pick(null);
        }}
      >
        {line && (
          <svg className="plot-area" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
            <defs>
              <linearGradient id={fill} x1="0" x2="0" y1="0" y2="1">
                <stop offset="0%" stopColor="currentColor" stopOpacity=".25" />
                <stop offset="100%" stopColor="currentColor" stopOpacity=".015" />
              </linearGradient>
            </defs>
            <path d={path + " V100 H" + points[0].x + "Z"} fill={"url(#" + fill + ")"} />
            {prior && (
              <path
                className="plot-prior"
                d={draw(coordinates(prior))}
                fill="none"
                stroke="currentColor"
                strokeDasharray="5 5"
                strokeWidth="2"
                vectorEffect="non-scaling-stroke"
              />
            )}
            <path
              d={path}
              fill="none"
              stroke="currentColor"
              strokeLinejoin="round"
              strokeWidth="2.6"
              vectorEffect="non-scaling-stroke"
            />
          </svg>
        )}
        <div className="plot-columns" aria-hidden="true">
          {series.map((point, i) => (
            <div key={point.label} data-active={(picked !== null && index === i) || undefined}>
              {line ? (
                <i style={{ top: points[i].y + "%" }} />
              ) : (
                <>
                  <span style={{ height: (point[metric] / scale.max) * 100 + "%" }} />
                  {prior && (
                    <span
                      className="plot-prior"
                      style={{ height: (prior[i][metric] / scale.max) * 100 + "%" }}
                    />
                  )}
                </>
              )}
              {(ticks.includes(i) || narrow.includes(i)) && (
                <small data-wide={ticks.includes(i)} data-narrow={narrow.includes(i)}>
                  {point.label}
                </small>
              )}
            </div>
          ))}
        </div>
        {picked !== null && (
          <span
            className="plot-caption"
            aria-hidden="true"
            style={{
              left: ((index + 0.5) / series.length) * 100 + "%",
              transform: `translateX(-${((index + 0.5) / series.length) * 100}%)`,
            }}
          >
            {prior ? (
              <>
                <span>本期 {describe(current)}</span>
                <span>上期 {describe(prior[index])}</span>
              </>
            ) : (
              caption
            )}
          </span>
        )}
        {series.length === 1 ? (
          <span className="sr-only">{caption}</span>
        ) : (
          <input
            type="range"
            style={{ "--bin": 100 / series.length + "%" } as CSSProperties}
            min={0}
            max={series.length - 1}
            value={index}
            aria-label={metrics.find((item) => item.key === metric)!.label + "趋势"}
            aria-valuetext={caption}
            onFocus={() => pick(index)}
            onBlur={() => pick(null)}
            onKeyDown={(event) => {
              if (event.key === "Escape") pick(null);
            }}
            onPointerMove={(event) => {
              if (event.pointerType !== "mouse" || event.buttons) return;
              const rect = event.currentTarget.getBoundingClientRect();
              const bin = Math.floor(((event.clientX - rect.left) / rect.width) * series.length);
              pick(Math.max(0, Math.min(series.length - 1, bin)));
            }}
            onChange={(event) => pick(event.currentTarget.valueAsNumber)}
          />
        )}
      </div>
    </div>
  );
}
