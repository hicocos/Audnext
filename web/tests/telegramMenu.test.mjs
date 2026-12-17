import assert from "node:assert/strict";
import test from "node:test";
import {
  applyPreset,
  menuPresets,
  menuProblem,
  previewText,
  textProblem,
  validMenuLink,
  visibleButtons,
} from "../src/lib/telegramMenu.ts";
import { telegramDemo } from "./telegramMenu.mjs";

const site = {
  name: "阅读{积分}",
  registration: "invite",
  maintenance: false,
  announcement: "今日公告",
  help: "",
  contact: "",
};
const defaults = () => telegramDemo({ ...site });

test("Telegram menu presets keep mandatory binding and custom copy, site policy wins", () => {
  const { menu, context } = defaults();
  menu.buttons[0].enabled = false;
  menu.buttons[2].label = "个人中心";
  const next = applyPreset(menu, menuPresets[2].ids);
  assert.equal(menuProblem(next), "");
  const ids = (guest) => visibleButtons(next, context, guest).map((b) => b.id);
  assert.deepEqual(ids(true), ["bind"]);
  assert.deepEqual(ids(false), ["account", "report", "discover", "quiz", "site"]);
  assert.equal(next.buttons[2].label, "个人中心");
  assert(!menu.buttons.find((b) => b.id === "quiz").enabled);
  context.points.enabled = true;
  assert.deepEqual(ids(false), ["account", "checkin", "listening", "report", "discover", "quiz", "site"]);
  context.points.rewards.checkin_points = 0;
  assert(!ids(false).includes("checkin"));
  context.site.maintenance = true;
  assert.deepEqual(ids(false), ["account", "site"]);
  assert.match(previewText(next, context, "welcome"), /暂时关闭注册/);
});

test("Telegram preview treats personal variables as plain text and never expands the substituted value", () => {
  const { menu, context } = defaults();
  menu.greeting = "{站名}\n你好，{用户名}\n{积分}";
  assert.equal(previewText(menu, context, "greeting"), "阅读{积分}\n你好，Momo_08\n未开放");
  for (const [key, text] of [
    ["welcome", "{用户名}"],
    ["reminder", "请续期"],
    ["help", "{公告}".repeat(4)],
    ["greeting", "{未知}"],
    ["welcome", "{{站名}}"],
    ["greeting", "{toString}"],
    ["welcome", "https://api.telegram.org/bot5000000001:" + "x".repeat(32) + "/"],
  ]) {
    assert(textProblem(text, key));
  }
  assert.equal(textProblem("服务截止 {到期时间}", "reminder"), "");
});

test("Telegram operators can customize HTTPS links, days and notifications within bounds", () => {
  assert(validMenuLink("https://t.me/example?start=reader"));
  assert(validMenuLink("https://example.org/听书"));
  for (const url of [
    "https://user:pass@example.com",
    "https://example.org/a b",
    "http://example.com",
    "javascript:alert(1)",
    "https://localhost",
    "https://service.local",
    "https://[::1]",
    "https://127.0.0.1",
    "https://example.org/\u202eabc",
    "https://good.org\\@example.org",
  ])
    assert(!validMenuLink(url), url);
  const { menu } = defaults();
  for (const update of [
    { plans: [0] },
    { plans: [30, 30] },
    { plans: [3651] },
    { lead_days: 31 },
    { hour: 12, end_hour: 9 },
  ]) {
    assert(menuProblem({ ...menu, ...update }));
  }
  assert.equal(menuProblem({ ...menu, plans: [1, 7, 30, 90, 365, 3650], hour: 0, end_hour: 24 }), "");
});
