import { Link } from "react-router";
import { BookHeadphones, Gift, KeyRound, MessagesSquare } from "lucide-react";
import { GlassCard, GlassInput, GlassSwitch, GlassTextarea } from "@/components/glass";
import { renewalCost } from "@/lib/membership";
import type { TelegramContext, TelegramMenu, TelegramServices as Services } from "@/lib/telegramMenu";

type Flag = { [K in keyof Services]: Services[K] extends boolean ? K : never }[keyof Services];
type Count = { [K in keyof Services]: Services[K] extends number ? K : never }[keyof Services];

export function TelegramServices({
  menu,
  context,
  change,
}: {
  menu: TelegramMenu;
  context: TelegramContext;
  change: (menu: TelegramMenu) => void;
}) {
  const s = menu.services;
  const update = (patch: Partial<Services>) => change({ ...menu, services: { ...s, ...patch } });
  const toggle = (key: Flag, label: string, description?: string, disabled = false) => (
    <GlassSwitch
      label={label}
      description={description}
      checked={s[key]}
      disabled={disabled}
      onChange={(enabled) => update({ [key]: enabled })}
    />
  );
  const number = (key: Count, label: string, min: number, max: number) => (
    <GlassInput
      label={label}
      type="number"
      min={min}
      max={max}
      value={s[key]}
      inputMode="numeric"
      onChange={(event) => update({ [key]: Number(event.target.value) })}
    />
  );
  const canRenew =
    context.points.enabled && menu.buttons.some((action) => action.id === "renew" && action.enabled);
  return (
    <>
      <GlassCard className="tg-service-group">
        <h2 className="tg-subtitle">
          <BookHeadphones size={18} />
          书库与收听
        </h2>
        {toggle("search", "搜索有声书")}
        {toggle("recent", "最近收听")}
        {toggle("library", "我的书库")}
      </GlassCard>
      <GlassCard className="tg-service-group">
        <h2 className="tg-subtitle">
          <KeyRound size={18} />
          账号与通知
        </h2>
        {toggle(
          "password_reset",
          "一次性密码重置",
          "链接 10 分钟有效，重置后所有设备须重新登录",
        )}
        {toggle(
          "vouchers",
          "私聊兑换续期码",
          "关闭 /renew 不影响网页兑换",
        )}
        <Link className="tg-link" to="/admin/invites?kind=renewal">
          前往续期码管理 →
        </Link>
        {toggle("announcements", "站点通知订阅")}
        <GlassInput
          label="首页欢迎图（可选）"
          type="url"
          value={s.welcome_image}
          onChange={(event) => update({ welcome_image: event.target.value })}
          placeholder="https://…"
          hint="仅限公开 HTTPS 图片，加载失败时显示文字"
        />
      </GlassCard>
      <GlassCard className="tg-service-group">
        <h2 className="tg-subtitle">
          <MessagesSquare size={18} />
          求书与工单
        </h2>
        {toggle("requests", "允许求有声书", "网页和私聊合计每人最多 3 张待处理工单")}
        {s.requests && (
          <>
            <GlassTextarea
              label="求书填写提示"
              value={s.request_hint}
              maxLength={500}
              rows={3}
              onChange={(event) => update({ request_hint: event.target.value })}
            />
            {toggle(
              "ticket_admin",
              "允许在私聊处理工单",
              "仅限求书工单，需在「工单与运营」单独授权",
            )}
          </>
        )}
      </GlassCard>
      <GlassCard className="tg-service-group">
        <h2 className="tg-subtitle">
          <Gift size={18} />
          积分与邀请
        </h2>
        {toggle("points", "积分明细")}
        {toggle(
          "auto_renew",
          "允许读者开启自动续期",
          canRenew
            ? "每次续期 30 天，扣 " + renewalCost(context.points, 30) + " 分，需读者确认"
            : "需同时开启站点积分和菜单中的积分续期",
        )}
        {toggle("leaderboard", "匿名积分榜", "读者自愿加入，按累计积分排名")}
        {s.leaderboard && number("leaderboard_limit", "上榜人数（3–30）", 3, 30)}
        {toggle("referrals", "邀请好友注册", "加入默认读者组。邀请码限用一次，未使用时重复领取仍为原码。")}
        {s.referrals && (
          <>
            <div className="tg-number-pair">
              {number("referral_limit", "每月邀请上限（次）", 1, 100)}
              {number("referral_valid_days", "邀请码有效期（天）", 1, 365)}
              {number("referral_days", "受邀会员有效期（天）", 1, 3650)}
              {number("referral_reward", "邀请成功奖励（分）", 0, 1000000)}
            </div>
            <p className="tg-small">
              好友注册并绑定 Telegram 后发奖。暂停注册时停发邀请码，关闭积分时停发奖励。
            </p>
          </>
        )}
      </GlassCard>
    </>
  );
}
