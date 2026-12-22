import { useState } from "react";
import { Link } from "react-router";
import { ChevronRight, History } from "lucide-react";
import { GlassCard, GlassTabs, InfoCallout } from "@/components/glass";
import { ListeningPlot } from "@/components/listening/ListeningPlot";
import { useAccountData } from "@/hooks/useAccountData";
import { useListeningRefresh } from "@/hooks/useListeningRefresh";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { durationValue } from "@/lib/overview";
import { formatPoints } from "@/lib/format";
import type { ListeningReport } from "@/lib/types";

export function ListeningCard() {
  const [days, setDays] = useState<"7" | "30">("7");
  const time_zone = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  const { data, error, reload, loading } = useAccountData<ListeningReport>(
    "/me/listening?" + new URLSearchParams({ days, time_zone }),
  );
  useListeningRefresh(reload);
  // App receipts do not dispatch browser progress events.
  useVisibleRefresh(days, () => {
    if (!loading) reload();
  }, 60_000, { onFocus: true, minInterval: 2_000 });
  const duration = durationValue(data?.totals.listened_ms ?? 0);
  const pending = !data && loading;
  return (
    <GlassCard className="personal-listening">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <h2>收听足迹</h2>
        <GlassTabs<"7" | "30">
          ariaLabel="收听足迹时段"
          value={days}
          onChange={setDays}
          items={[
            { value: "7", label: "近 7 天" },
            { value: "30", label: "近 30 天" },
          ]}
          size="sm"
        />
      </div>
      {error && (
        <InfoCallout tone="warning" title="暂时无法读取收听记录">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {pending || data ? (
        <>
          {pending && <span role="status" className="sr-only">正在读取收听记录…</span>}
          <dl aria-hidden={pending || undefined}>
            <div>
              <dt>累计时长</dt>
              <dd>
                <strong>{data ? duration.value : "—"}</strong> {duration.unit}
              </dd>
            </div>
            <div>
              <dt>收听天数</dt>
              <dd>
                <strong>{data?.series.filter((point) => point.listened_ms > 0).length ?? "—"}</strong> 天
              </dd>
            </div>
            <div>
              <dt>听过的书</dt>
              <dd>
                <strong>{data ? formatPoints(data.totals.books) : "—"}</strong> 本
              </dd>
            </div>
          </dl>
          {data?.totals.listened_ms ? (
            <ListeningPlot mode="bars" metric="listened_ms" key={days} report={data} />
          ) : (
            <div className="listening-plot">
              <div className="plot-track grid place-content-center" aria-hidden={pending || undefined}>
                {data ? (
                  <p className="flex flex-wrap items-center justify-center gap-2 text-sm text-[var(--ink-secondary)]">
                    暂无收听记录
                    <Link className="text-link" to="/reader/catalog">
                      浏览书架 <ChevronRight size={15} />
                    </Link>
                  </p>
                ) : (
                  <span className="animate-pulse">正在读取收听记录…</span>
                )}
              </div>
            </div>
          )}
        </>
      ) : null}
      <footer>
        <span>仅统计已同步的可见书目</span>
        <Link className="text-link" to="/reader/collections?tab=recent">
          <History size={15} />
          收听历史
          <ChevronRight size={14} />
        </Link>
      </footer>
    </GlassCard>
  );
}
