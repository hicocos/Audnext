import { useState } from "react";
import { ArrowUpRight, Send } from "lucide-react";
import { GlassCard, GlassSwitch, RefreshButton } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";

interface Profile {
  username: string;
  revision: number;
  registered_at: string;
  subscribed: boolean;
  schedule: { lead_days: number; hour: number; end_hour: number } | null;
}

const endpoint = "/me/telegram";
const hour = (value: number) => String(value).padStart(2, "0") + ":00";

export function TelegramProfileCard() {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [saving, setSaving] = useState(false);
  const { data, loading, error, reload, update } = useAccountData<Profile>(endpoint);
  useVisibleRefresh(
    !saving,
    () => {
      if (!loading) reload();
    },
    30_000,
    { onFocus: true, minInterval: 2000 },
  );
  async function choose(subscribed: boolean) {
    if (!data || loading || saving) return;
    setSaving(true);
    try {
      const next = await accountRequest<Profile>(endpoint, "PUT", { revision: data.revision, subscribed });
      update(() => next);
      notify(next.subscribed ? "已订阅 Telegram 到期提醒" : "已退订 Telegram 到期提醒", "success");
    } catch (reason) {
      notify(describeError(reason), "error");
      reload();
    } finally {
      setSaving(false);
    }
  }
  const time = data?.schedule;
  return (
    <GlassCard className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="inline-flex items-center gap-2 font-semibold">
          <Send size={17} aria-hidden />
          Telegram 绑定
        </h2>
        {data && (
          <a
            className="inline-flex items-center gap-1 text-sm font-medium text-[var(--accent-strong)] break-all"
            href={"https://t.me/" + encodeURIComponent(data.username) + "?start=menu"}
            target="_blank"
            rel="noopener noreferrer"
          >
            @{data.username}
            <ArrowUpRight size={15} aria-hidden />
          </a>
        )}
      </div>
      {data && (
        <>
          <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
            已于 {formatShortDateTime(data.registered_at)} 绑定。如需更换 Telegram，请联系站点管理员。
          </p>
          {(time || data.subscribed) && (
            <GlassSwitch
              label="Telegram 到期提醒"
              checked={data.subscribed}
              disabled={loading || saving}
              onChange={choose}
              description={
                time
                  ? "到期前 " +
                    time.lead_days +
                    " 天内，北京时间 " +
                    hour(time.hour) +
                    " 至 " +
                    hour(time.end_hour) +
                    " 私聊提醒一次。"
                  : "提醒已暂停，仍可退订。"
              }
            />
          )}
        </>
      )}
      {error && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p role="alert" className="text-sm">
            {error}
          </p>
          <RefreshButton failed loading={loading} onClick={reload}>
            重新读取
          </RefreshButton>
        </div>
      )}
      {loading && !data && (
        <p role="status" className="text-sm">
          正在读取绑定状态…
        </p>
      )}
    </GlassCard>
  );
}
