import { useState } from "react";
import { useAccountData } from "@/hooks/useAccountData";
import { endpoint, type CodeEntry } from "@/lib/invitations";
import { InfoCallout } from "@/components/glass";
import { Pager } from "@/components/Pager";
import { formatFullDateTime as date } from "@/lib/format";

interface Redemption {
  username: string | null;
  source: "web" | "telegram" | "registration";
  redeemed_at: string;
  previous_expiry: string | null;
  membership_expires_at: string | null;
}
const sources = { web: "网页", telegram: "Telegram", registration: "注册" };
export function RedemptionLog({ row }: { row: CodeEntry }) {
  const [page, show] = useState(1);
  const { data, loading, error, reload } = useAccountData<{ items: Redemption[]; total: number }>(
    endpoint + "/" + row.code_id + "/redemptions?kind=" + row.kind + "&page=" + page,
  );
  const pages = Math.ceil((data?.total ?? 0) / 20);
  return (
    <section className="code-log">
      <div className="code-split">
        <h3>使用记录</h3>
        <span className="code-muted">近 180 天</span>
      </div>
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {loading && !data && <p role="status">正在加载…</p>}
      {data && !data.items.length && <p className="code-muted">暂无可查看的记录</p>}
      {data?.items.map((r, i) => (
        <div key={i} className="code-log-row">
          <div className="code-split">
            <strong>{r.username ?? "已注销读者"}</strong>
            <span>{sources[r.source]}</span>
          </div>
          {row.kind === "renewal" && (
            <p>
              {r.previous_expiry && date(r.previous_expiry) + " → "}
              {r.membership_expires_at ? date(r.membership_expires_at) : "长期有效"}
            </p>
          )}
          <span className="code-muted">{date(r.redeemed_at)} 使用</span>
        </div>
      ))}
      <Pager
        label="使用记录翻页"
        current={page}
        total={pages}
        busy={loading}
        previous={page > 1 ? () => show(page - 1) : undefined}
        next={pages > page ? () => show(page + 1) : undefined}
      />
    </section>
  );
}
