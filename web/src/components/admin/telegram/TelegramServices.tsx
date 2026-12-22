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
  const toggle = (key: Flag, label: string, description: string, disabled = false) => (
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
        {toggle("search", "搜索有声书", "支持书名、作者和演播者，最多展示 8 本可播放的书。")}
        {toggle("recent", "最近收听", "读者主动查询时显示最近 2 本书及进度。")}
        {toggle("library", "我的书库", "按书库显示可播放数量。打开书籍仍需网站登录。")}
      </GlassCard>
      <GlassCard className="tg-service-group">
        <h2 className="tg-subtitle">
          <KeyRound size={18} />
          账号与通知
        </h2>
        {toggle(
          "password_reset",
          "一次性密码重置",
          "已绑定读者确认后领取 10 分钟有效的链接。修改密码后所有设备需要重新登录。",
        )}
        {toggle(
          "vouchers",
          "私聊兑换续期码",
          "允许读者发送 /renew 兑换站点续期码。此开关仅影响私聊，网页兑换始终独立可用。",
        )}
        <Link className="tg-link" to="/admin/invites?kind=renewal">
          前往续期码管理 →
        </Link>
        {toggle(
          "announcements",
          "站点通知订阅",
          "仅向主动订阅的读者广播。到期提醒在「消息与提醒」单独配置。",
        )}
        <GlassInput
          label="首页欢迎图（可选）"
          type="url"
          value={s.welcome_image}
          onChange={(event) => update({ welcome_image: event.target.value })}
          placeholder="https://…"
          hint="填写公开 HTTPS 图片地址。Telegram 无法加载时会发送文字版首页。"
        />
      </GlassCard>
      <GlassCard className="tg-service-group">
        <h2 className="tg-subtitle">
          <MessagesSquare size={18} />
          求书与工单
        </h2>
        {toggle("requests", "允许求有声书", "网页和私聊共用工单。每人最多同时保留 3 张待处理工单。")}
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
              "需在「工单与运营」验证管理员密码并单独授权。只可查看、受理、回复和完成求书工单。",
            )}
          </>
        )}
      </GlassCard>
      <GlassCard className="tg-service-group">
        <h2 className="tg-subtitle">
          <Gift size={18} />
          积分与邀请
        </h2>
        {toggle("points", "积分明细", "显示余额、累计获得、签到天数与最近 5 笔变动。")}
        {toggle(
          "auto_renew",
          "允许读者开启自动续期",
          canRenew
            ? "每次续期 30 天，当前需 " + renewalCost(context.points, 30) + " 分。读者确认后才会自动扣分。"
            : "需要同时开启站点积分和菜单中的积分续期。未满足条件时不会扣分。",
        )}
        {toggle("leaderboard", "匿名积分榜", "按累计获得积分排序，读者需主动加入，随时可以退出。")}
        {s.leaderboard && number("leaderboard_limit", "上榜人数（3–30）", 3, 30)}
        {toggle("referrals", "邀请好友注册", "使用默认读者组。邀请码限用一次，未使用时重复领取会显示原码。")}
        {s.referrals && (
          <>
            <div className="tg-number-pair">
              {number("referral_limit", "每月邀请上限（次）", 1, 100)}
              {number("referral_valid_days", "邀请码有效期（天）", 1, 365)}
              {number("referral_days", "受邀会员有效期（天）", 1, 3650)}
              {number("referral_reward", "邀请成功奖励（分）", 0, 1000000)}
            </div>
            <p className="tg-small">
              好友完成注册并同时绑定 Telegram 后才发放奖励。站点暂停注册时无法领取邀请码，关闭积分时不发奖励。
            </p>
          </>
        )}
      </GlassCard>
    </>
  );
}
