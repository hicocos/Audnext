import type { PointsPolicy, RewardRules } from "./types";

export const features = {
  register: ["注册新账号", "私聊收集邀请码和用户名，密码留在网页设置。"],
  bind: ["绑定已有账号", "在网站绑定页输入绑定码和当前密码，无需退出登录或填写邀请码。"],
  account: ["我的账号", "查询会员到期时间、积分和设备额度。"],
  checkin: ["每日签到", "按站点规则签到，跨端每天只领一次。"],
  listening: ["听书任务", "查看今日进度，达标后领取网站积分。"],
  renew: ["积分续期", "先确认方案与扣分，再延长会员期限。"],
  report: ["听书周报", "统计近七天的时长、收听天数和连续天数。"],
  discover: ["随机听一本", "在有播放权限的书库中抽一本，还能换一本。"],
  quiz: ["猜书挑战", "根据作者或演播者猜书名，不影响积分。"],
  remind: ["到期提醒", "由读者主动订阅，可随时退订。"],
  feedback: ["消息与反馈", "打开网站的个人消息与反馈页。"],
  help: ["公告与帮助", "未绑定和已绑定读者都能查看。"],
  site: ["打开网站", "打开网站首页，按网站要求登录。"],
} as const;

export type Feature = keyof typeof features;
export type Color = "plain" | "primary" | "success" | "danger";
export type Audience = "guest" | "member" | "all";
export type TelegramTemplate = "welcome" | "greeting" | "help" | "reminder";
export type TelegramButton = { label: string; style: Color; enabled: boolean };
export type TelegramAction = TelegramButton & { id: Feature };
export type TelegramLink = TelegramButton & { url: string; audience: Audience };
export interface TelegramServices {
  library: boolean;
  recent: boolean;
  search: boolean;
  points: boolean;
  requests: boolean;
  ticket_admin: boolean;
  password_reset: boolean;
  vouchers: boolean;
  auto_renew: boolean;
  referrals: boolean;
  referral_days: number;
  referral_valid_days: number;
  referral_limit: number;
  referral_reward: number;
  leaderboard: boolean;
  leaderboard_limit: number;
  announcements: boolean;
  welcome_image: string;
  reminder_days: number[];
  request_hint: string;
}

export interface TelegramMenu {
  services: TelegramServices;
  columns: number;
  buttons: TelegramAction[];
  links: TelegramLink[];
  welcome: string;
  greeting: string;
  help: string;
  reminder: string;
  plans: number[];
  quiz_mode: "mixed" | "authors" | "narrators";
  quiz_rounds: number;
  lead_days: number;
  hour: number;
  end_hour: number;
}

export interface TelegramContext {
  site: {
    name: string;
    announcement: string;
    help: string;
    contact: string;
    registration: string;
    maintenance: boolean;
  };
  points: PointsPolicy & { rewards: RewardRules };
  checkin_challenge: boolean;
}

export const styleLabels: Record<Color, string> = {
  plain: "默认",
  primary: "蓝色",
  success: "绿色",
  danger: "红色",
};

export const textNames: Record<TelegramTemplate, string> = {
  welcome: "欢迎语",
  greeting: "个人菜单",
  help: "公告与帮助",
  reminder: "到期提醒",
};

const siteFields: Record<string, number> = { 站名: 160, 公告: 1000, 帮助: 600, 联系方式: 400 };
const personalFields: Record<string, number> = { 站名: 160, 用户名: 120, 到期时间: 20, 积分: 20 };

export function fields(name: TelegramTemplate) {
  return name === "welcome" || name === "help" ? siteFields : personalFields;
}

export const menuPresets: { label: string; ids: Feature[] }[] = [
  { label: "精简菜单", ids: ["account", "site"] },
  { label: "会员自助", ids: ["account", "checkin", "renew", "remind", "site"] },
  { label: "听书互动", ids: ["account", "checkin", "listening", "report", "discover", "quiz", "site"] },
];

export function applyPreset(menu: TelegramMenu, ids: Feature[]): TelegramMenu {
  return {
    ...menu,
    buttons: menu.buttons.map((b) =>
      ["register", "bind", "help"].includes(b.id) ? b : { ...b, enabled: ids.includes(b.id) },
    ),
  };
}

export function reason(id: Feature, context: TelegramContext) {
  const { site, points } = context;
  if (id === "register" && (site.registration === "closed" || site.maintenance)) return "站点暂停注册";
  if (site.maintenance && !["bind", "account", "site", "help"].includes(id)) return "站点维护中";
  if (["checkin", "listening", "renew"].includes(id) && !points.enabled) return "站点积分已关闭";
  if (id === "checkin" && !points.rewards.checkin_points) return "未设置签到奖励";
  if (id === "listening" && !points.rewards.listen_points) return "未设置听书奖励";
  return "";
}

export function visibleButtons(menu: TelegramMenu, context: TelegramContext, guest: boolean) {
  const buttons: (TelegramAction | TelegramLink)[] = menu.buttons.filter(
    (b) =>
      b.enabled &&
      !reason(b.id, context) &&
      (b.id === "help" || guest === ["register", "bind"].includes(b.id)),
  );
  for (const link of menu.links)
    if (link.enabled && (link.audience === "all" || link.audience === (guest ? "guest" : "member")))
      buttons.push(link);
  return buttons;
}

function clean(value: string, multiline = false) {
  return (
    value.trim() &&
    ![...value].some((c) => {
      const n = c.codePointAt(0)!;
      return (
        (n < 32 && !(multiline && c === "\n")) ||
        (n >= 127 && n < 160) ||
        (n >= 0x2028 && n <= 0x202e) ||
        (n >= 0x2066 && n <= 0x2069)
      );
    }) &&
    !/[1-9]\d{0,15}:[a-zA-Z0-9_-]{24,128}/.test(value)
  );
}

export function validMenuLink(value: string) {
  if (!value.startsWith("https://") || !clean(value) || /[\s\\]/.test(value) || [...value].length > 512)
    return false;
  try {
    const { hostname, username, password } = new URL(value);
    return (
      !username &&
      !password &&
      hostname.includes(".") &&
      !/^[\d.]+$/.test(hostname) &&
      !/\.(localhost|local)$/.test(hostname) &&
      hostname
        .split(".")
        .every((part) => /^[a-z0-9-]+$/i.test(part) && !part.startsWith("-") && !part.endsWith("-"))
    );
  } catch {
    return false;
  }
}

export function textProblem(text: string, name: TelegramTemplate) {
  if (!clean(text, true) || [...text].length > 400) return "请填写 1 至 400 个字符，不能包含令牌或控制字符。";
  const variables = fields(name);
  let size = 0;
  const rest = text.replace(/\{([^{}]+)\}/g, (token: string, key: string) => {
    if (!Object.hasOwn(variables, key)) return token;
    size += variables[key];
    return "";
  });
  if (/[{}]/.test(rest)) return "请使用下方提供的变量，并检查大括号是否配对。";
  if (size + rest.length > 3200) return "替换变量后可能过长，请减少重复的变量。";
  if (name === "reminder" && !text.includes("{到期时间}")) return "请保留 {到期时间}，让读者知道何时到期。";
  return "";
}

export function menuProblem(menu: TelegramMenu) {
  const s = menu.services;
  if (s.welcome_image && !validMenuLink(s.welcome_image)) return "欢迎图需要有效的 HTTPS 图片网址。";
  if (!clean(s.request_hint, true) || [...s.request_hint].length > 500)
    return "请填写 1 至 500 个字的求书提示。";
  const valid = (n: number, min: number, max: number) => Number.isInteger(n) && n >= min && n <= max;
  if (
    s.reminder_days.length > 6 ||
    s.reminder_days.some((d, i) => !valid(d, 0, 30) || (i > 0 && s.reminder_days[i - 1] <= d))
  )
    return "提醒时点需为 0 至 30 天，最多 6 个，按天数从大到小排列。";
  if (!valid(s.leaderboard_limit, 3, 30)) return "排行榜人数需为 3 至 30 人。";
  if (
    !valid(s.referral_limit, 1, 100) ||
    !valid(s.referral_reward, 0, 1000000) ||
    !valid(s.referral_days, 1, 3650) ||
    !valid(s.referral_valid_days, 1, 365)
  )
    return "请检查邀请次数、奖励和有效天数。";
  for (const [name, title] of Object.entries(textNames)) {
    const key = name as TelegramTemplate;
    const error = textProblem(menu[key], key);
    if (error) return title + " · " + error;
  }
  for (const b of [...menu.buttons, ...menu.links]) {
    if (!clean(b.label) || [...b.label].length > 18 || b.label !== b.label.trim())
      return ("id" in b ? features[b.id][0] : "自定义链接") + " · 按钮名需为 1 至 18 个字符，首尾不含空格。";
  }
  if (menu.links.some((l) => !validMenuLink(l.url))) return "请为每个链接填写有效的 HTTPS 网址。";
  if (
    !menu.plans.length ||
    menu.plans.length > 6 ||
    menu.plans.some((n) => !Number.isInteger(n) || n < 1 || n > 3650) ||
    new Set(menu.plans).size !== menu.plans.length
  )
    return "续期方案需为 1 至 3650 天，最多 6 档，天数不能重复。";
  if (!Number.isInteger(menu.lead_days) || menu.lead_days < 1 || menu.lead_days > 30)
    return "提醒时间需提前 1 至 30 天。";
  if (menu.hour < 0 || menu.end_hour > 24 || menu.hour >= menu.end_hour)
    return "提醒结束时间应晚于开始时间。";
  return "";
}

function clip(source: string, n: number) {
  const chars = [...source.trim().replace(/\s+/gu, " ")];
  return chars.length <= n ? chars.join("") : chars.slice(0, n - 1).join("") + "…";
}

// This local preview never calls the Bot API or interpolates actual reader data.
export function previewText(menu: TelegramMenu, context: TelegramContext, name: TelegramTemplate) {
  const { site, points } = context;
  const values: Record<string, string> = {
    站名: clip(site.name, 80),
    公告: clip(site.announcement, 500),
    帮助: clip(site.help, 300),
    联系方式: clip(site.contact, 200),
    用户名: "Momo_08",
    积分: points.enabled ? "320" : "未开放",
    到期时间: "2027-05-28 20:00",
  };
  const base =
    menu[name]
      .replace(/\{([^{}]+)\}/g, (token: string, key: string) =>
        Object.hasOwn(values, key) ? values[key] : token,
      )
      .trim() || values["站名"];
  if (name === "welcome") {
    if (site.registration === "closed" || site.maintenance)
      return values["站名"] + "\n暂时关闭注册，已有账号可以绑定。";
    if (!menu.buttons.some((b) => b.id === "register" && b.enabled))
      return values["站名"] + "\n请先获取绑定码，再到网站绑定已有账号或注册新账号。";
  }
  if (name === "greeting" && site.maintenance) return base + "\n站点维护中，部分操作已暂停。";
  return name === "reminder" ? base + "\n（北京时间）" : base;
}
