import type { TelegramSettings } from "./telegram";
import {
  features,
  textNames,
  type Feature,
  type TelegramMenu,
  type TelegramTemplate,
} from "./telegramMenu.ts";

export const telegramSections = {
  overview: "Telegram 机器人",
  connection: "机器人连接",
  binding: "登录与绑定",
  community: "频道与群组",
  menu: "菜单按钮",
  services: "读者服务",
  messages: "消息与提醒",
  operations: "工单与广播",
};

export type TelegramSection = keyof typeof telegramSections;
export type Editor = "menu" | "messages" | "services";
export type BindingScope = "optional" | "new" | "all";

export function sectionFrom(value: string | null): TelegramSection {
  return value && Object.hasOwn(telegramSections, value) ? (value as TelegramSection) : "overview";
}

export function telegramPath(tab: TelegramSection, item?: string) {
  const params = new URLSearchParams();
  if (tab !== "overview") params.set("tab", tab);
  if (item) params.set("item", item);
  return "/admin/telegram" + (params.size ? "?" + params : "");
}

export function bindingScope(config: Pick<TelegramSettings, "enabled" | "new_users_only">): BindingScope {
  return !config.enabled ? "optional" : config.new_users_only ? "new" : "all";
}

export const scopeNames = { optional: "自愿绑定", new: "仅新注册", all: "全部读者" };

export function scopeImpact(config: Pick<TelegramSettings, "unbound" | "unbound_new">, scope: BindingScope) {
  return scope === "all" ? config.unbound : scope === "new" ? config.unbound_new : 0;
}

export function bindingUpdate(config: TelegramSettings, scope: BindingScope) {
  if (scope === "optional") return { enabled: false, running: config.running };
  return {
    enabled: true,
    running: true,
    new_users_only: scope === "new",
    confirm_freeze: true,
    expected_unbound: scopeImpact(config, scope),
  };
}

export const featureGroups = {
  guest: { title: "注册与绑定", ids: ["register", "bind"] },
  home: { title: "读者首页", ids: ["account", "checkin", "help", "site", "lines"] },
  books: { title: "书库与收听", ids: ["report", "discover", "quiz"] },
  rewards: { title: "积分与邀请", ids: ["listening", "renew"] },
  support: { title: "求书与工单", ids: ["feedback"] },
  settings: { title: "账号与通知", ids: ["remind"] },
} satisfies Record<string, { title: string; ids: Feature[] }>;

export const serviceGroups = {
  books: { title: "书库与收听", flags: ["search", "recent", "library"], hint: "搜书、最近收听、我的书库" },
  settings: {
    title: "账号与通知",
    flags: ["password_reset", "vouchers", "announcements"],
    hint: "找回密码、续期码、接收公告",
  },
  support: { title: "求书与工单", flags: ["requests", "ticket_admin"], hint: "提交求书、填写提示、私聊处理" },
  rewards: {
    title: "积分与邀请",
    flags: ["points", "auto_renew", "leaderboard", "referrals"],
    hint: "积分明细、自动续期、排行榜、邀请好友",
  },
} as const;
export type ServiceGroup = keyof typeof serviceGroups;

type Entry = {
  tab: TelegramSection;
  item?: string;
  name: string;
  terms?: string;
};

const destinations: Entry[] = [
  { tab: "connection", name: "连接机器人", terms: "令牌 token botfather 更新 测试 启动 停止 清除 配置" },
  { tab: "binding", name: "登录与绑定", terms: "账号 强制绑定 自愿绑定 仅新注册 全部读者 范围 限制 冻结" },
  { tab: "community", name: "频道与群组", terms: "入群验证 加入权限 频道 群组 邀请链接" },
  {
    tab: "community",
    item: "departure",
    name: "退群后的处理",
    terms: "退出 宽限期 保留 冻结 自动删除账号 提醒 退群提醒",
  },
  { tab: "community", item: "prompt", name: "加入社群提示", terms: "入群提示 消息 群组" },
  { tab: "menu", item: "layout", name: "菜单布局", terms: "单列 双列 预设 快速搭配 按钮 顺序" },
  { tab: "menu", item: "links", name: "自定义链接", terms: "跳转 外链 网址" },
  { tab: "operations", item: "tickets", name: "工单授权", terms: "管理员 求书 工单处理" },
  { tab: "operations", item: "broadcast", name: "公告广播", terms: "群发 推送 消息 发送通知" },
  { tab: "operations", item: "delivery", name: "投递记录", terms: "失败 重试 发送记录" },
  { tab: "messages", item: "welcome", name: "欢迎语和欢迎图", terms: "图片 初次 私聊 未绑定" },
  { tab: "messages", item: "greeting", name: "读者问候语", terms: "已绑定 个人菜单 欢迎语 文案" },
  { tab: "messages", item: "help", name: "帮助文案", terms: "公告 联系方式" },
  {
    tab: "messages",
    item: "reminder",
    name: "到期提醒",
    terms: "时间 提前 天数 多次 会员 到期通知 订阅 退订 默认订阅",
  },
  ...Object.entries(serviceGroups).map(([key, group]) => ({
    tab: "services" as const,
    item: key,
    name: group.title,
    terms:
      group.hint +
      {
        settings: " 重置密码 兑换 站点通知 通知订阅 退订 默认订阅 订阅通知",
        books: " 搜索有声书 在听 播放 书库",
        support: " 管理员 私聊工单 提交求书",
        rewards: " 邀请码 邀请奖励 续费 自动扣分 积分榜",
      }[key],
  })),
];

const aliases: Partial<Record<Feature, string>> = {
  lines: "线路网址 线路名称 备用地址 主线 直连 CF 兼容线路",
  renew: "兑换 续费 方案 天数",
  quiz: "题目 局数 作者 演播者",
  site: "网站 入口 控制台",
};

export function findSettings(query: string, menu: TelegramMenu) {
  const words = query.toLowerCase().trim().split(/\s+/);
  if (!words[0]) return [];
  const buttons: Entry[] = menu.buttons.map((b) => ({
    tab: "menu",
    item: b.id,
    name: features[b.id],
    terms: b.label + " 按钮 " + (aliases[b.id] ?? ""),
  }));
  return [...destinations, ...buttons]
    .filter(({ tab, name, terms }) => {
      const content = [telegramSections[tab], name, terms].join(" ").toLowerCase();
      return words.every((word) => content.includes(word));
    })
    .sort((a, b) => Number(b.name.includes(query.trim())) - Number(a.name.includes(query.trim())));
}

// The server stores the three editors in one versioned document. Summarize
// actual changes even after the user has navigated back to the directory.
export function menuChanges(original: TelegramMenu, next: TelegramMenu): Entry[] {
  const result: Entry[] = [];
  const different = (a: unknown, b: unknown) => JSON.stringify(a) !== JSON.stringify(b);
  if (
    next.columns !== original.columns ||
    different(
      next.buttons.map((b) => b.id),
      original.buttons.map((b) => b.id),
    )
  )
    result.push({ tab: "menu", name: "菜单布局" });
  for (const b of next.buttons) {
    if (
      different(
        b,
        original.buttons.find((a) => a.id === b.id),
      )
    )
      result.push({ tab: "menu", item: b.id, name: features[b.id] });
  }
  if (different(next.links, original.links)) result.push({ tab: "menu", item: "links", name: "自定义链接" });
  if (different(next.plans, original.plans)) result.push({ tab: "menu", item: "renew", name: "续期方案" });
  if (next.quiz_mode !== original.quiz_mode || next.quiz_rounds !== original.quiz_rounds)
    result.push({ tab: "menu", item: "quiz", name: "猜书挑战" });
  for (const key of Object.keys(textNames) as TelegramTemplate[]) {
    if (original[key] !== next[key]) result.push({ tab: "messages", item: key, name: textNames[key] });
  }
  if (original.services.welcome_image !== next.services.welcome_image)
    result.push({ tab: "messages", item: "welcome", name: "欢迎图" });
  if (
    original.lead_days !== next.lead_days ||
    original.hour !== next.hour ||
    original.end_hour !== next.end_hour ||
    different(original.services.reminder_days, next.services.reminder_days)
  )
    result.push({ tab: "messages", item: "reminder", name: "提醒时间" });
  const groups: Record<ServiceGroup, (keyof TelegramMenu["services"])[]> = {
    books: [...serviceGroups.books.flags],
    settings: [...serviceGroups.settings.flags],
    support: [...serviceGroups.support.flags, "request_hint"],
    rewards: [
      ...serviceGroups.rewards.flags,
      "leaderboard_limit",
      "referral_limit",
      "referral_valid_days",
      "referral_days",
      "referral_reward",
    ],
  };
  for (const key of Object.keys(groups) as ServiceGroup[]) {
    if (groups[key].some((field) => next.services[field] !== original.services[field]))
      result.push({ tab: "services", item: key, name: serviceGroups[key].title });
  }
  return result.filter((entry, i) => result.findIndex((a) => a.name === entry.name) === i);
}
