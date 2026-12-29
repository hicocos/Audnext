import assert from "node:assert/strict";
import test from "node:test";
import {
  bindingScope,
  bindingUpdate,
  findSettings,
  menuChanges,
  scopeImpact,
  sectionFrom,
  telegramPath,
} from "../src/lib/telegramAdmin.ts";
import { menuIssue } from "../src/lib/telegramMenu.ts";

const menu = {
  services: {
    library: true,
    welcome_image: "",
    request_hint: "请输入书名",
    reminder_days: [],
    leaderboard_limit: 10,
    referral_days: 30,
    referral_limit: 3,
    referral_valid_days: 7,
    referral_reward: 5,
  },
  buttons: [
    { id: "lines", enabled: false, label: "备用地址" },
    { id: "checkin", enabled: true, label: "签到" },
  ],
  welcome: "欢迎",
  greeting: "你好",
  reminder: "{到期时间}",
  help: "帮助",
  links: [],
  plans: [30],
  lead_days: 3,
  hour: 9,
  end_hour: 21,
  columns: 2,
};

test("Telegram settings lookup maps common tasks and custom labels to the correct editor", () => {
  for (const [word, tab, item] of [
    ["线路", "menu", "lines"],
    ["备用地址", "menu", "lines"],
    ["签到", "menu", "checkin"],
    ["  TOKEN ", "connection"],
    ["强制绑定", "binding"],
    ["退群", "community", "departure"],
    ["站点通知", "services", "settings"],
    ["自动续期", "services", "rewards"],
    ["搜索有声书", "services", "books"],
    ["欢迎图", "messages", "welcome"],
    ["到期提醒", "messages", "reminder"],
    ["广播", "operations", "broadcast"],
  ]) {
    const match = findSettings(word, menu)[0];
    assert.equal(match?.tab, tab, word);
    assert.equal(match.item, item, word);
  }
  assert.equal(sectionFrom("constructor"), "overview");
  assert.equal(sectionFrom("community"), "community");
  assert.equal(telegramPath("menu", "lines"), "/admin/telegram?tab=menu&item=lines");
  assert.deepEqual(findSettings(" ", menu), []);
});

test("binding policy updates preserve service state and attach the selected impact count", () => {
  const config = { enabled: true, running: true, new_users_only: false, unbound: 12, unbound_new: 2 };
  assert.equal(bindingScope(config), "all");
  assert.deepEqual(bindingUpdate(config, "optional"), { running: true, enabled: false });
  for (const [scope, expected] of [
    ["all", 12],
    ["new", 2],
  ]) {
    assert.equal(scopeImpact(config, scope), expected);
    assert.deepEqual(bindingUpdate(config, scope), {
      enabled: true,
      running: true,
      new_users_only: scope === "new",
      confirm_freeze: true,
      expected_unbound: expected,
    });
  }
});

test("a shared menu draft identifies edits and directs invalid input to its own screen", () => {
  const draft = structuredClone(menu);
  assert.deepEqual(menuChanges(menu, draft), []);
  draft.buttons[0].enabled = true;
  draft.services.library = false;
  draft.greeting = "下午好";
  assert.deepEqual(
    menuChanges(menu, draft)
      .map((x) => x.item)
      .sort(),
    ["books", "greeting", "lines"],
  );
  assert.equal(menuIssue(draft).item, "lines");
  draft.buttons[0].urls = ["https://books.example.org"];
  assert.equal(menuIssue(draft), undefined);
  draft.reminder = "无到期变量";
  assert.equal(menuIssue(draft).item, "reminder");
  draft.services.request_hint = "";
  assert.equal(menuIssue(draft).item, "support");
});
