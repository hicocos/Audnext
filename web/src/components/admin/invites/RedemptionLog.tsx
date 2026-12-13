import { useState } from "react";
import { Link } from "react-router";
import { ChevronRight } from "lucide-react";
import { useAccountData } from "@/hooks/useAccountData";
import { formatFullDateTime } from "@/lib/format";
import type { Invite, InviteRedemption } from "@/lib/types";
import { GlassButton, InfoCallout } from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";

export function RedemptionLog({ invite }: { invite: Invite }) {
  const [trail, setTrail] = useState<string[]>([]);
  const path =
    "/admin/invites/" + invite.invite_id + "/redemptions" + (trail.length ? "?after=" + trail.at(-1) : "");
  const { data, loading, error, reload } = useAccountData<{
    items: InviteRedemption[];
    next_after: string | null;
  }>(path);
  return (
    <div className="space-y-4 text-sm">
      <p>累计领取 {invite.uses} 次，以下仅列出最近 180 天的记录。</p>
      {loading && <PageLoading />}
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {data &&
        (data.items.length ? (
          <ul className="divide-y divide-[var(--glass-border-subtle)]">
            {data.items.map((row) => (
              <li key={row.user_id} className="flex flex-wrap items-center justify-between gap-1 py-3">
                {row.username ? (
                  <Link
                    className="inline-flex min-w-0 items-center gap-1 text-[var(--accent)]"
                    to={"/admin/users?q=" + encodeURIComponent(row.username)}
                  >
                    {row.username}
                    <ChevronRight size={14} />
                  </Link>
                ) : (
                  "已注销账号"
                )}
                <span className="text-xs text-[var(--ink-muted)]">{formatFullDateTime(row.redeemed_at)}</span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-[var(--ink-muted)]">近 180 天没有领取记录。</p>
        ))}
      <div className="flex flex-wrap gap-2">
        {trail.length > 0 && <GlassButton onClick={() => setTrail(trail.slice(0, -1))}>上一页</GlassButton>}
        {data?.next_after && (
          <GlassButton onClick={() => setTrail([...trail, data.next_after!])}>下一页</GlassButton>
        )}
      </div>
    </div>
  );
}
