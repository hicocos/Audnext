import { useState, type ReactNode } from "react";
import { Link } from "react-router";
import { BookHeadphones, ChevronDown, Gift, KeyRound, MessagesSquare } from "lucide-react";
import { GlassCard, GlassInput, GlassSwitch, GlassTextarea } from "@/components/glass";
import { serviceGroups, telegramPath, type ServiceGroup } from "@/lib/telegramAdmin";
import { renewalCost } from "@/lib/membership";
import type { TelegramContext, TelegramMenu, TelegramServices as Services } from "@/lib/telegramMenu";

type Flag = { [K in keyof Services]: Services[K] extends boolean ? K : never }[keyof Services];
type Count = { [K in keyof Services]: Services[K] extends number ? K : never }[keyof Services];

export function TelegramServices({
  menu,
  context,
  change,
  item,
  onGroup,
}: {
  item: string;
  onGroup: (group?: ServiceGroup) => void;
  menu: TelegramMenu;
  context: TelegramContext;
  change: (menu: TelegramMenu) => void;
}) {
  const s = menu.services;
  const [open, expand] = useState<ServiceGroup | undefined>(
    Object.hasOwn(serviceGroups, item) ? (item as ServiceGroup) : undefined,
  );
  function group(id: ServiceGroup, Icon: typeof Gift, children: ReactNode) {
    const { flags, title, hint } = serviceGroups[id];
    const enabled = flags.filter((flag) => s[flag] && (flag !== "ticket_admin" || s.requests)).length;
    return (
      <GlassCard padding="none" className="tg-group-card">
        <button
          type="button"
          className="tg-setting-row"
          aria-label={title}
          aria-expanded={open === id}
          onClick={() => {
            const next = open === id ? undefined : id;
            expand(next);
            onGroup(next);
          }}
        >
          <span className="tg-setting-icon">
            <Icon size={18} />
          </span>
          <span className="flex-1 min-w-0">
            <span className="tg-row-title">{title}</span>
            <span className="tg-row-description">{hint}</span>
          </span>
          <span className="tg-small">
            已开 {enabled}/{flags.length}
          </span>
          <ChevronDown className={open === id ? "rotate-180" : undefined} size={16} />
        </button>
        {open === id && <div className="tg-service-group tg-border">{children}</div>}
      </GlassCard>
    );
  }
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
      <p className="tg-note">选择一组功能，设置读者可以在私聊中做什么。</p>
      {group(
        "books",
        BookHeadphones,
        <>
          {toggle("search", "搜索有声书")}
          {toggle("recent", "最近收听")}
          {toggle("library", "我的书库")}
        </>,
      )}
      {group(
        "settings",
        KeyRound,
        <>
          {toggle("password_reset", "一次性密码重置", "链接 10 分钟有效，重置后所有设备须重新登录")}
          {toggle("vouchers", "私聊兑换续期码", "关闭 /renew 不影响网页兑换")}
          <Link className="tg-link" to="/admin/invites?kind=renewal">
            前往续期码管理 →
          </Link>
          {toggle(
            "announcements",
            "发送站点通知",
            "绑定后默认接收公告。读者可自行退订，关闭此开关会暂停全站广播。",
          )}
          {s.announcements && (
            <Link className="tg-link" to={telegramPath("operations", "broadcast")}>
              前往公告广播 →
            </Link>
          )}
        </>,
      )}
      {group(
        "support",
        MessagesSquare,
        <>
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
              {toggle("ticket_admin", "允许在私聊处理工单", "仅限求书工单。每位管理员还需单独授权。")}
            </>
          )}
          {s.requests && s.ticket_admin && (
            <Link className="tg-link" to={telegramPath("operations", "tickets")}>
              前往工单授权 →
            </Link>
          )}
        </>,
      )}
      {group(
        "rewards",
        Gift,
        <>
          {toggle("points", "积分明细")}
          {!context.points.enabled && (
            <p className="tg-small">
              当前未开启站点积分。
              <Link className="tg-inline-link" to="/admin/points">
                设置积分
              </Link>
            </p>
          )}
          {toggle(
            "auto_renew",
            "允许读者开启自动续期",
            canRenew
              ? "每次续期 30 天，扣 " + renewalCost(context.points, 30) + " 分，需读者确认"
              : "需同时开启站点积分和菜单中的积分续期",
          )}
          {s.auto_renew && !canRenew && context.points.enabled && (
            <Link className="tg-link" to={telegramPath("menu", "renew")}>
              设置积分续期按钮 →
            </Link>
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
        </>,
      )}
    </>
  );
}
