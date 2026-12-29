import { useState } from "react";
import { Link, useNavigate } from "react-router";
import {
  ArrowUpRight,
  Bot,
  ChevronRight,
  CircleHelp,
  KeyRound,
  LayoutGrid,
  Megaphone,
  MessageCircle,
  Search,
  Send,
  Settings2,
  Share2,
  SlidersHorizontal,
  UsersRound,
  X,
} from "lucide-react";
import { GlassBadge, GlassButton, GlassCard, GlassModal, InfoCallout } from "@/components/glass";
import {
  bindingScope,
  findSettings,
  scopeImpact,
  scopeNames,
  telegramPath,
  telegramSections,
  type TelegramSection,
} from "@/lib/telegramAdmin";
import { requiredRooms, roomLabel } from "@/lib/telegramCommunity";
import type { TelegramSettings } from "@/lib/telegram";
import type { TelegramMenu } from "@/lib/telegramMenu";
import { TelegramShare } from "./TelegramShare";

export function BotIdentity({ config }: { config: TelegramSettings }) {
  const online = config.running && config.online;
  const state = !config.configured
    ? "尚未连接"
    : !config.readable
      ? "令牌不可用"
      : !config.running
        ? "已停止"
        : online
          ? "在线"
          : config.retry_at
            ? "正在重试"
            : "连接中";
  return (
    <div className="tg-identity">
      <span className="tg-bot-logo">
        <Send size={23} aria-hidden />
      </span>
      <div className="min-w-0">
        <h2 className="break-all font-semibold">{config.username ? "@" + config.username : "连接机器人"}</h2>
        <span className="tg-status" data-online={online}>
          <span aria-hidden />
          {state}
        </span>
      </div>
    </div>
  );
}

type Props = {
  config: TelegramSettings;
  menu: TelegramMenu;
  canRegister: boolean;
};

export function TelegramOverview({ config, menu, canRegister }: Props) {
  const [sharing, share] = useState(false);
  const [query, search] = useState("");
  const navigate = useNavigate();
  const results = findSettings(query, menu);
  const scope = bindingScope(config);
  const groups = requiredRooms(config.community);
  const rooms = groups.length === 2 ? "两项均生效" : "仅" + (groups[0] ? roomLabel[groups[0]] : "");
  const stats = config.community_stats;
  const lines = config.menu.buttons.find((b) => b.id === "lines");
  const hasIssues = !config.key_available || (config.configured && !config.readable) || !!config.retry_at;

  function row(tab: TelegramSection, Icon: typeof Bot, description: string, status?: string) {
    return (
      <Link key={tab} className="tg-setting-row" to={telegramPath(tab)}>
        <span className="tg-setting-icon">
          <Icon size={19} aria-hidden />
        </span>
        <span className="min-w-0 flex-1">
          <span className="tg-row-title">
            {telegramSections[tab]}
            {status && <GlassBadge tone="accent">{status}</GlassBadge>}
          </span>
          <span className="tg-row-description">{description}</span>
        </span>
        <ChevronRight size={17} aria-hidden />
      </Link>
    );
  }
  return (
    <>
      <GlassCard className="tg-bot-card" padding="none">
        <div className="tg-line tg-identity-row">
          <BotIdentity config={config} />
          <div className="flex flex-wrap gap-2">
            {config.running && config.username && (
              <GlassButton size="sm" onClick={() => share(true)}>
                <Share2 size={15} />
                分享入口
              </GlassButton>
            )}
            <Link
              className={
                "glass-button button-sm " + (config.running && !hasIssues ? "button-glass" : "button-tinted")
              }
              to={telegramPath("connection")}
            >
              <Settings2 size={16} />
              {config.running ? "连接设置" : config.configured ? "启动机器人" : "去连接"}
            </Link>
          </div>
        </div>
        {hasIssues || !config.running ? (
          <p className="tg-bot-tip">
            {hasIssues
              ? "请到连接设置检查令牌和网络。"
              : config.configured
                ? "机器人已停止。启动后，读者才能在私聊中使用菜单。"
                : "先在 BotFather 创建机器人，复制令牌到连接设置。也可以先编辑菜单。"}
          </p>
        ) : (
          <div className="tg-overview-counts">
            <div>
              <strong>{config.bound}</strong>已绑定
            </div>
            <Link to={config.enabled ? "/admin/users?status=telegramBlocked" : "/admin/users"}>
              <strong>{config.enabled ? scopeImpact(config, scope) : config.unbound}</strong>
              <span>
                {config.enabled ? "待绑定" : "未绑定"} <ArrowUpRight size={12} aria-hidden />
              </span>
            </Link>
            <Link to={telegramPath("messages", "reminder")}>
              <strong>{config.subscribed}</strong>订阅到期提醒
            </Link>
          </div>
        )}
      </GlassCard>

      <div className="tg-finder">
        <form
          role="search"
          className="tg-search"
          onSubmit={(event) => {
            event.preventDefault();
            if (results[0]) navigate(telegramPath(results[0].tab, results[0].item));
          }}
        >
          <Search size={18} aria-hidden />
          <input
            value={query}
            type="search"
            aria-label="搜索机器人设置"
            autoComplete="off"
            onChange={(e) => search(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") search("");
            }}
            placeholder="搜索设置，如线路、签到、退群"
          />
          {query && (
            <button type="button" aria-label="清空搜索" onClick={() => search("")}>
              <X size={16} />
            </button>
          )}
        </form>
        <div className="tg-quick-links">
          <Link to={telegramPath("menu", "lines")}>线路网址</Link>
          <Link to={telegramPath("messages", "welcome")}>欢迎语</Link>
          <Link to={telegramPath("messages", "reminder")}>到期提醒</Link>
        </div>
      </div>
      {query.trim() ? (
        <GlassCard className="tg-directory" padding="none">
          <h2 role="status">
            {results.length ? "匹配到 " + results.length + " 项设置" : "未找到设置，试试其他关键词"}
          </h2>
          {results.map((entry) => (
            <Link
              className="tg-setting-row"
              key={telegramPath(entry.tab, entry.item)}
              to={telegramPath(entry.tab, entry.item)}
            >
              <span className="flex-1">{entry.name}</span>
              <span className="tg-small">{telegramSections[entry.tab]}</span>
              <ChevronRight size={17} aria-hidden />
            </Link>
          ))}
        </GlassCard>
      ) : (
        <div className="tg-directories">
          <GlassCard className="tg-directory" padding="none">
            <h2>私聊内容</h2>
            {row(
              "menu",
              LayoutGrid,
              "设置按钮、线路网址和外部链接",
              lines?.enabled ? "线路已开启" : undefined,
            )}
            {row("services", SlidersHorizontal, "搜书、积分、邀请和求书等功能")}
            {row("messages", MessageCircle, "欢迎图、问候语、帮助和到期提醒")}
          </GlassCard>
          <GlassCard className="tg-directory" padding="none">
            <h2>账号与管理</h2>
            {row(
              "binding",
              KeyRound,
              scope === "all"
                ? "所有读者须绑定后才能登录"
                : scope === "new"
                  ? "仅强制绑定期间注册的读者须绑定"
                  : "读者可直接登录",
              scopeNames[scope],
            )}
            {row(
              "community",
              UsersRound,
              "设置入群验证和退群后的处理",
              groups.length ? (config.enabled ? rooms : "未生效") : "未开启",
            )}
            {row("operations", Megaphone, "工单授权、发送公告和投递记录")}
          </GlassCard>
        </div>
      )}
      {config.enabled && stats && (stats.failed > 0 || stats.deleting > 0) && (
        <InfoCallout tone="warning">
          入群验证异常 {stats.failed} 人，退群后待删除 {stats.deleting} 人。
          <Link className="tg-inline-link" to={telegramPath("community")}>
            查看详情
          </Link>
        </InfoCallout>
      )}
      <GlassModal open={sharing} size="sm" title="分享机器人" onClose={() => share(false)}>
        {config.username && <TelegramShare username={config.username} registration={canRegister} />}
        <p className="tg-small mt-4 flex items-start gap-2">
          <CircleHelp size={16} className="mt-0.5 shrink-0" aria-hidden />
          链接和二维码只打开机器人。读者仍需按本站规则注册或绑定账号。
        </p>
      </GlassModal>
    </>
  );
}
