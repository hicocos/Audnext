import { useState } from "react";
import { ArrowUpRight, Eye, Send } from "lucide-react";
import { GlassTabs } from "@/components/glass";
import type { TelegramSettings } from "@/lib/telegram";
import {
  previewText,
  lineReply,
  visibleButtons,
  type TelegramMenu,
  type TelegramTemplate,
  type Feature,
  type Color,
} from "@/lib/telegramMenu";
import { renewalCost } from "@/lib/membership";

type Section = "books" | "rewards" | "support" | "settings";
const groups: Record<Section, { label: string; items: Feature[] }> = {
  books: { label: "🎧 书库与收听", items: ["report", "discover", "quiz"] },
  rewards: { label: "💎 积分与邀请", items: ["listening", "renew"] },
  support: { label: "📮 求书与工单", items: ["feedback"] },
  settings: { label: "🔐 账号与通知", items: ["remind"] },
};
const examples = {
  search: "🔍 搜索有声书\n\n请发送书名、作者或演播者，最多 100 个字。",
  recent:
    "🎧 最近收听\n\n1. 《山海经》\n    已听 36.5% · 7 小时 42 分钟\n\n2. 《西游记》\n    已听 12.0% · 38 小时",
  library: "📚 我的书库\n\n名著有声书 · 87 本\n历史故事 · 32 本",
  tickets: "📮 我的工单\n\n选择工单查看详情和管理员回复。",
  points: "💎 我的积分\n\n可用余额   320 分\n累计获得   620 分\n连续签到   7 天",
  news: "站点通知 · 已订阅\n\n可在下方退订，或发送「退订通知」。到期提醒和工单回复不受影响。",
  reset: "🔑 重置登录密码\n\n重置链接仅供本人使用。密码修改后所有设备都要重新登录。",
  voucher: "🎟️ 使用续期码\n\n请发送管理员发放的续期码。预览后需要再次确认，邀请码无法续期。",
  board: "🏆 匿名积分榜\n\n1. 读者 3D87F2   715 分\n2. 读者 5BC26E   540 分",
};
export type Screen =
  | TelegramTemplate
  | Exclude<Feature, "help">
  | "link"
  | Section
  | keyof typeof examples
  | "referral"
  | "request"
  | "auto";
type Button = { label: string; style?: Color; external?: boolean; open: () => void };

const views = [
  { value: "welcome" as const, label: "未绑定" },
  { value: "greeting" as const, label: "已绑定" },
];

export function TelegramPreview({
  config,
  menu,
  view,
  setView,
  initial,
}: {
  initial?: Screen;
  config: TelegramSettings;
  menu: TelegramMenu;
  view: TelegramTemplate;
  setView: (value: TelegramTemplate) => void;
}) {
  const [page, go] = useState<Screen | undefined>(initial);
  const [quiz, setQuiz] = useState({ round: 0, score: 0, result: "" });
  const { context } = config;
  const { points, site } = context;
  const { rewards } = points;
  const guest = view === "welcome";
  const home = () => {
    go(undefined);
    if (view !== "greeting" && view !== "welcome") setView("greeting");
  };
  const screen = page ?? view;
  let text = "";
  let buttons: Button[] = [];
  let columns = 1;
  const open = (id: Screen, label: string, external = false): Button => ({
    label,
    external,
    open: () => {
      if (id === "quiz") setQuiz({ round: 0, score: 0, result: "" });
      go(id);
    },
  });
  const s = menu.services;
  const member = visibleButtons(menu, context, false);
  const renderActions = (key?: Section): Button[] =>
    visibleButtons(menu, context, guest)
      .filter((b) => {
        if (!("id" in b)) return !key;
        const id = b.id;
        return key
          ? groups[key].items.includes(id)
          : !Object.values(groups).some((g) => g.items.includes(id));
      })
      .map((b) => ({
        ...open("id" in b ? b.id : "link", b.label, !("id" in b) || ["site", "feedback"].includes(b.id)),
        style: b.style,
      }));
  const sectionButtons = (key: Section) => {
    const result = renderActions(key);
    if (site.maintenance) return result;
    const add = (enabled: boolean, id: Screen, label: string) => {
      if (enabled) result.push(open(id, label));
    };
    switch (key) {
      case "books":
        add(s.search, "search", "🔍 搜索有声书");
        add(s.recent, "recent", "最近收听");
        add(s.library, "library", "我的书库");
        break;
      case "rewards":
        add(s.points && points.enabled, "points", "我的积分");
        add(s.referrals && site.registration !== "closed", "referral", "邀请好友");
        add(s.leaderboard && points.enabled, "board", "匿名积分榜");
        add(s.auto_renew && member.some((b) => "id" in b && b.id === "renew"), "auto", "到期自动续期");
        break;
      case "support":
        add(s.requests, "request", "求有声书");
        add(s.requests, "tickets", "我的工单");
        break;
      case "settings":
        add(s.password_reset, "reset", "重置登录密码");
        add(s.vouchers, "voucher", "使用续期码");
        add(s.announcements, "news", "站点通知");
        break;
    }
    return result;
  };
  switch (screen) {
    case "welcome":
    case "greeting":
      text = previewText(menu, context, screen);
      columns = menu.columns;
      buttons = renderActions();
      if (!guest) {
        text += "\n\n🟢   账号正常\n有效期   2027-05-28 20:00" + (points.enabled ? "\n积分   320 分" : "");
        for (const key of Object.keys(groups) as Section[]) {
          if (sectionButtons(key).length) buttons.push(open(key, groups[key].label));
        }
      }
      break;
    case "books":
    case "rewards":
    case "settings":
    case "support":
      buttons = sectionButtons(screen);
      text = groups[screen].label + (buttons.length ? "" : "\n\n没有可用功能，读者首页将隐藏此分组。");
      columns = menu.columns;
      break;
    case "request":
      text =
        "📮 求有声书\n\n" + s.request_hint + "\n\n最多同时保留 3 张待处理工单。请勿发送密码或个人联系方式。";
      buttons = [open("link", "复制填写模板")];
      break;
    case "referral":
      text =
        "🎁 好友邀请\n\n邀请码  ••••••••••••\n好友会员期限  " +
        s.referral_days +
        " 天\n有效期  " +
        s.referral_valid_days +
        " 天";
      break;
    case "auto":
      text =
        "到期自动续期 · 未开启\n\n每次延长 30 天，最多扣除 " + renewalCost(points, 30) + " 分。可随时关闭。";
      buttons = [open("link", "同意并开启")];
      break;
    case "library":
    case "points":
    case "search":
    case "board":
    case "recent":
    case "reset":
    case "tickets":
    case "news":
    case "voucher":
      text = examples[screen];
      if (screen === "reset") buttons = [open("link", "生成一次性链接")];
      if (screen === "board") buttons = [open("link", "自愿加入排行榜")];
      if (screen === "news") buttons = [open("link", "退订通知")];
      if (screen === "tickets") buttons = [open("link", "1 · 已受理 · 史记")];
      break;
    case "help":
    case "reminder":
      text = previewText(menu, context, screen);
      break;
    case "register":
      text =
        site.registration === "invite"
          ? "请发送本站邀请码或邀请链接。还没有邀请码？请先向管理员索取。"
          : "请输入网站用户名。请勿发送密码。";
      break;
    case "bind":
      text =
        "绑定码  ••••-••••-••••\n\n已有账号用原密码和绑定码登录，无需邀请码。新账号按网站规则注册。\n\n绑定码 10 分钟内有效。请勿转发或在聊天中发送密码。";
      break;
    case "account":
      text =
        "我的账号  Momo_08\nTelegram 已绑定\n到期时间  2027-05-28 20:00（北京时间）" +
        (points.enabled ? "\n积分余额  320 分" : "") +
        "\n已用设备  2 / 5";
      buttons = [open("site", "个人中心", true), open("site", "设备安全", true)];
      if (points.enabled && menu.buttons.some((b) => b.id === "renew" && b.enabled))
        buttons.push(open("renew", "积分续期"));
      break;
    case "checkin":
      text = context.checkin_challenge
        ? "签到需要人机验证，请在网站的个人中心完成。"
        : "签到成功\n连续签到 1 天，今日获得 " +
          rewards.checkin_points +
          " 分\n积分余额  " +
          (320 + rewards.checkin_points) +
          " 分";
      break;
    case "listening":
      text =
        "听书任务\n今天已听 " +
        rewards.listen_minutes +
        " / " +
        rewards.listen_minutes +
        " 分钟\n本周已领取 2 天\n可领取 " +
        rewards.listen_points +
        " 积分";
      break;
    case "renew":
      text =
        "积分续期\n当前余额  320 分\n原到期时间  2027-05-28 20:00（北京时间）\n\n选择时长后再确认，价格已含网站折扣。";
      buttons = menu.plans.map((d) => open("link", d + " 天 · " + renewalCost(points, d) + " 分"));
      break;
    case "report":
      text =
        "听书周报 · 05.01 至 05.07\n\n▂▅▁·█▃▆   近 7 天\n累计收听 3 小时 26 分钟，共 6 天\n今天已听 46 分钟，连续收听 3 天。";
      break;
    case "discover":
      text = "试试听这一本\n\n《山海经》\n时长  6 小时 20 分钟";
      buttons = [open("site", "打开书籍", true)];
      break;
    case "quiz": {
      const sample = [
        ["吴承恩", "阿山", "西游记", "水浒传", "红楼梦"],
        ["曹雪芹", "听风", "儒林外史", "红楼梦", "西游记"],
        ["罗贯中", "云中客", "聊斋志异", "红楼梦", "三国演义"],
        ["施耐庵", "青岚", "水浒传", "儒林外史", "三国演义"],
        ["蒲松龄", "南方", "水浒传", "聊斋志异", "西游记"],
      ];
      const { round, score, result } = quiz;
      if (round >= menu.quiz_rounds) {
        text = result + "挑战完成 · 答对 " + score + " / " + round + " 题";
        buttons = [open("quiz", "再来一局")];
        break;
      }
      const [author, narrator, ...titles] = sample[round];
      const credit =
        menu.quiz_mode === "narrators" || (menu.quiz_mode === "mixed" && round % 2 === 1)
          ? "演播者是「" + narrator + "」"
          : "作者是「" + author + "」";
      const letters = ["A", "B", "C"];
      const right = round % 3;
      text =
        result +
        "猜书挑战 · 第 " +
        (round + 1) +
        " / " +
        menu.quiz_rounds +
        " 题\n哪本书的" +
        credit +
        "？\n" +
        titles.map((t, i) => letters[i] + "   《" + t + "》").join("\n") +
        "\n\n每题限答一次，不消耗或发放积分。";
      columns = 3;
      buttons = letters.map((label, i) => ({
        label,
        open: () =>
          setQuiz({
            round: round + 1,
            score: score + Number(i === right),
            result:
              (i === right ? "答对了！" : "正确答案是") +
              "  " +
              letters[right] +
              " · 《" +
              titles[right] +
              "》\n\n",
          }),
      }));
      break;
    }
    case "remind":
      text =
        "到期提醒 · 已订阅单次提醒\n\n会员到期前 " +
        menu.lead_days +
        " 天内，北京时间 " +
        clock(menu.hour) +
        " 至 " +
        clock(menu.end_hour) +
        " 私聊提醒一次。续期后以新到期时间为准。可随时发送「退订」。";
      if (s.reminder_days.length)
        text +=
          "\n可选多次提醒 · " +
          s.reminder_days.map((day) => (day ? "提前 " + day + " 天" : "到期后")).join("、");
      buttons = [open("reminder", "查看提醒示例"), open("link", "退订提醒")];
      break;
    case "lines": {
      const button = menu.buttons.find((b) => b.id === "lines");
      text = button?.enabled
        ? lineReply(button).text || "请先填写线路网址。"
        : "线路按钮已关闭，启用后读者可以点击查看网址。";
      break;
    }
    case "site":
    case "feedback":
      text = screen === "site" ? "读者将在浏览器打开站点。" : "读者将进入个人中心的「消息与反馈」。";
      break;
    case "link":
      text = "预览到此结束。没有打开外部链接或扣除积分。";
      break;
  }
  if (screen !== "welcome" && screen !== "greeting") buttons.push({ label: "‹ 返回首页", open: home });
  return (
    <div className="tg-preview" aria-label="私聊预览" role="region">
      <div className="tg-line tg-preview-top">
        <span className="inline-flex items-center gap-1.5 text-sm font-semibold">
          <Eye size={16} aria-hidden />
          私聊预览
        </span>
        <GlassTabs
          size="sm"
          value={guest ? "welcome" : "greeting"}
          ariaLabel="预览身份"
          items={views}
          onChange={(v) => {
            go(undefined);
            setView(v);
          }}
        />
      </div>
      <div className="tg-preview-thread">
        <div className="tg-preview-profile">
          <span>
            <Send size={17} aria-hidden />
          </span>
          <strong>{config.username ? "@" + config.username : site.name}</strong>
        </div>
        <div className="tg-bubble">
          {s.welcome_image && (screen === "greeting" || screen === "welcome") && text.length <= 1024 && (
            <div className="mb-2 rounded-lg bg-[var(--glass-bg-subtle)] px-3 py-5 text-center text-xs">
              欢迎图 · 预览不请求外部网址
            </div>
          )}
          {text}
        </div>
        <div className="tg-keyboard" data-columns={columns}>
          {buttons.map((b, i) => (
            <button
              key={i}
              data-style={b.style}
              type="button"
              onClick={b.open}
              aria-label={"预览 · " + b.label}
            >
              {b.label}
              {b.external && <ArrowUpRight size={12} aria-hidden />}
            </button>
          ))}
        </div>
      </div>
      <p className="tg-small">预览使用示例账号，不发送消息或扣分。</p>
    </div>
  );
}
export function clock(hour: number) {
  return String(hour).padStart(2, "0") + ":00";
}
