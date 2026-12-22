import { useState } from "react";
import { ArrowUpRight, Send } from "lucide-react";
import { GlassCard, GlassSwitch, RefreshButton } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import { TelegramPairing, useTelegramPairing } from "@/components/TelegramPairing";

interface Profile {
  username: string;
  revision: number;
  registered_at: string;
  subscribed: boolean;
  series: boolean;
  announcements: boolean;
  announcements_available: boolean;
  leaderboard: boolean;
  leaderboard_available: boolean;
  auto_renew_limit: number | null;
  schedule: { lead_days: number; hour: number; end_hour: number; days: number[] } | null;
}

type Preference =
  | { subscribed: boolean; series?: boolean }
  | { announcements: boolean }
  | { leaderboard: boolean }
  | { auto_renew: false };

const endpoint = "/me/telegram";
const hour = (value: number) => String(value).padStart(2, "0") + ":00";

export function TelegramProfileCard() {
  const { accountRequest, site } = useApp();
  const pairing = useTelegramPairing();
  const bound = !!pairing.data?.bound;
  const bot = pairing.data
    ? pairing.data.running
      ? pairing.data.username
      : null
    : (site?.telegram_service ?? site?.telegram_bot);
  const { notify } = useToast();
  const [saving, setSaving] = useState(false);
  const { data, loading, error, reload, update } = useAccountData<Profile>(bound ? endpoint : null);
  useVisibleRefresh(
    bound && !saving,
    () => {
      if (!loading) reload();
    },
    30_000,
    { onFocus: true, minInterval: 2000 },
  );
  async function choose(preference: Preference, success: string) {
    if (!data || loading || saving) return;
    setSaving(true);
    try {
      const next = await accountRequest<Profile>(endpoint, "PUT", {
        revision: data.revision,
        ...preference,
      });
      update(() => next);
      notify(success, "success");
    } catch (reason) {
      notify(describeError(reason), "error");
      reload();
    } finally {
      setSaving(false);
    }
  }
  const time = data?.schedule;
  if (!bot && !bound) return null;
  return (
    <GlassCard className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="inline-flex items-center gap-2 font-semibold">
          <Send size={17} aria-hidden />
          Telegram 绑定
        </h2>
        {bot && (
          <a
            className="inline-flex items-center gap-1 text-sm font-medium text-[var(--accent-strong)] break-all"
            href={"https://t.me/" + encodeURIComponent(bot) + "?start=menu"}
            target="_blank"
            rel="noopener noreferrer"
          >
            @{bot}
            <ArrowUpRight size={15} aria-hidden />
          </a>
        )}
      </div>
      {!bot && <p className="text-sm text-[var(--ink-secondary)]">机器人已暂停，仍可取消订阅和授权。</p>}
      <TelegramPairing status={pairing} />
      {data && (
        <>
          {(time || data.subscribed) && (
            <GlassSwitch
              label="Telegram 到期提醒"
              checked={data.subscribed}
              disabled={loading || saving}
              onChange={(subscribed) =>
                choose({ subscribed }, subscribed ? "已订阅 Telegram 到期提醒" : "已退订 Telegram 到期提醒")
              }
              description={
                time
                  ? data.series
                    ? "按已选的多次提醒日程发送。"
                    : "到期前 " +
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
          {time && data.subscribed && time.days?.length > 0 && (
            <GlassSwitch
              label="多次提醒"
              checked={data.series}
              disabled={saving || loading}
              description={
                time.days.map((day) => (day ? "提前 " + day + " 天" : "到期后")).join("、") +
                "，北京时间 " +
                hour(time.hour) +
                " 至 " +
                hour(time.end_hour) +
                " 内发送。"
              }
              onChange={(series) =>
                choose({ subscribed: true, series }, series ? "已切换为多次提醒" : "已切换为单次提醒")
              }
            />
          )}
          {(data.announcements_available || data.announcements) && (
            <GlassSwitch
              label="Telegram 站点通知"
              checked={data.announcements}
              disabled={saving || loading}
              description={
                data.announcements_available
                  ? "在私聊接收管理员发送的站点公告。退订后仍可收到工单回复。"
                  : "站点通知已暂停，仍可退订。"
              }
              onChange={(announcements) =>
                choose({ announcements }, announcements ? "已订阅站点通知" : "已退订站点通知")
              }
            />
          )}
          {(data.leaderboard_available || data.leaderboard) && (
            <GlassSwitch
              label="匿名积分榜"
              checked={data.leaderboard}
              disabled={saving || loading}
              description={
                data.leaderboard_available
                  ? "按累计获得的积分参与排名。其他读者只能看到匿名编号和累计积分。"
                  : "匿名积分榜已暂停，仍可退出。"
              }
              onChange={(leaderboard) =>
                choose({ leaderboard }, leaderboard ? "已加入匿名积分榜" : "已退出匿名积分榜")
              }
            />
          )}
          {data.auto_renew_limit != null && (
            <GlassSwitch
              label="到期自动续期"
              checked
              disabled={saving || loading}
              description={
                "每次续期 30 天，最多扣除 " +
                data.auto_renew_limit +
                " 分。关闭后如需重新开启，请到私聊中确认价格。"
              }
              onChange={() => choose({ auto_renew: false }, "已关闭到期自动续期")}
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
