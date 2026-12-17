import { useState } from "react";
import { ArrowUpRight, Eye, Send } from "lucide-react";
import { GlassTabs } from "@/components/glass";
import type { TelegramSettings } from "@/lib/telegram";
import {
  previewText,
  visibleButtons,
  type TelegramMenu,
  type TelegramTemplate,
  type Feature,
  type Color,
} from "@/lib/telegramMenu";
import { renewalCost } from "@/lib/membership";

type Screen = TelegramTemplate | Exclude<Feature, "help"> | "link";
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
}: {
  config: TelegramSettings;
  menu: TelegramMenu;
  view: TelegramTemplate;
  setView: (value: TelegramTemplate) => void;
}) {
  const [page, go] = useState<Screen>();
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
  switch (screen) {
    case "welcome":
    case "greeting":
      text = previewText(menu, context, screen);
      columns = menu.columns;
      buttons = visibleButtons(menu, context, guest).map((b) => ({
        ...open("id" in b ? b.id : "link", b.label, !("id" in b) || ["site", "feedback"].includes(b.id)),
        style: b.style,
      }));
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
        "到期提醒 · 未订阅\n\n会员到期前 " +
        menu.lead_days +
        " 天内，北京时间 " +
        clock(menu.hour) +
        " 至 " +
        clock(menu.end_hour) +
        " 私聊提醒一次。续期后以新到期时间为准。可随时发送「退订」。";
      buttons = [open("reminder", "查看提醒示例")];
      break;
    case "site":
    case "feedback":
      text = screen === "site" ? "读者将在浏览器打开站点。" : "读者将进入个人中心的「消息与反馈」。";
      break;
    case "link":
      text = "预览到此结束。没有打开外部链接或扣除积分。";
      break;
  }
  if (screen !== "welcome" && screen !== "greeting") buttons.push({ label: "返回菜单", open: home });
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
        <div className="tg-bubble">{text}</div>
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
      <p className="tg-small">可点按体验。使用示例账号，不会发送消息或扣分。</p>
    </div>
  );
}
export function clock(hour: number) {
  return String(hour).padStart(2, "0") + ":00";
}
