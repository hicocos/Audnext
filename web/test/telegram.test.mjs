import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { bindingCode, botLink, shouldSuggestBinding, validBotToken } from "../src/lib/telegram.ts";
import { communityPayload, communityProblem, initialCommunity } from "../src/lib/telegramCommunity.ts";
import { menuProblem, previewText, textProblem } from "../src/lib/telegramMenu.ts";

test("binding codes exclude ambiguous characters and cannot be used as bot tokens", () => {
  assert.equal(bindingCode(" 2345-abcd efgH "), "2345ABCDEFGH");
  for (const value of ["2345ABCD0FGH", "2345ABCDIFGH", "2345ABCDEFGO", "TG-2345ABCDEFGH", "2345ABCDE"]) {
    assert.equal(bindingCode(value), "");
  }
  assert.equal(validBotToken("2345ABCDEFGH"), false);
  assert.equal(validBotToken("4503599627370496:" + "z".repeat(32)), false);
  assert.equal(validBotToken("777:" + "z".repeat(32)), true);
  assert.equal(botLink("reader_bot", "bind"), "https://t.me/reader_bot?start=bind");
});

test("only an unbound, exempt reader sees the reminder when registration requires the same bot", () => {
  const bot = "reader_bot";
  const reader = { running: true, username: bot, required: false, bound: false, operator: false };
  assert.equal(shouldSuggestBinding(bot, false, reader), true);
  assert.equal(shouldSuggestBinding(undefined, false, reader), false);
  assert.equal(shouldSuggestBinding(bot, true, reader), false);
  assert.equal(shouldSuggestBinding(bot, false, undefined), false);
  for (const change of [{ required: true }, { bound: true }, { running: false }, { username: "old_bot" }]) {
    assert.equal(shouldSuggestBinding(bot, false, { ...reader, ...change }), false);
  }
});

test("leaving a community has separate access and deletion timers that are off by default", () => {
  const draft = initialCommunity(11);
  draft.group.enabled = true;
  draft.group.target = " @reader_group ";
  const original = communityPayload(draft);
  assert.equal(original.grace_hours, 0);
  assert.equal(original.delete_after_days, null);
  assert.equal(original.group.target, "@reader_group");
  draft.deletion = true;
  draft.days = "14";
  draft.graceHours = "72";
  assert.equal(communityProblem(draft), "");
  const body = communityPayload(draft);
  assert.equal(body.grace_hours, 72);
  assert.equal(body.delete_after_days, 14);
  for (const value of ["", "-1", "1.5", "721", "Infinity"]) {
    assert.ok(communityProblem({ ...draft, graceHours: value }));
  }
  assert.equal(communityProblem({ ...draft, graceHours: "720" }), "");
  draft.group.enabled = false;
  assert.equal(communityPayload(draft).grace_hours, 0);
  assert.equal(communityPayload(draft).delete_after_days, null);
});

test("reader service settings validate reminder order, open HTTPS images and referral limits", () => {
  const services = {
    request_hint: "请输入书名",
    welcome_image: "https://books.example.org/poster.webp",
    reminder_days: [30, 14, 7, 3, 1, 0],
    leaderboard_limit: 10,
    referral_days: 20,
    referral_valid_days: 1,
    referral_reward: 0,
    referral_limit: 3,
  };
  const menu = {
    buttons: [],
    links: [],
    plans: [30],
    welcome: "{站名}",
    greeting: "{用户名}",
    help: "帮助",
    reminder: "{到期时间}",
    lead_days: 3,
    hour: 8,
    end_hour: 20,
  };
  const problem = (changes) => menuProblem({ ...menu, services: { ...services, ...changes } });
  assert.equal(problem({}), "");
  assert.equal(problem({ reminder_days: [] }), "");
  for (const reminder_days of [[0, 3], [3, 3], [31], [2.5], [9, 7, 6, 5, 3, 1, 0]]) {
    assert.ok(problem({ reminder_days }));
  }
  for (const welcome_image of ["https://localhost/a", "https://user@host.test/a", "http://site.test/a"]) {
    assert.ok(problem({ welcome_image }));
  }
  for (const changes of [
    { request_hint: " " },
    { referral_days: 0 },
    { referral_reward: -1 },
    { referral_limit: 101 },
    { leaderboard_limit: 31 },
  ]) {
    assert.ok(problem(changes));
  }
  assert.ok(textProblem("{用户名}", "welcome"));
  assert.ok(textProblem("即将到期", "reminder"));
  assert.equal(
    previewText(
      menu,
      { site: { name: "听书站", announcement: "", help: "", contact: "" }, points: { enabled: true } },
      "greeting",
    ),
    "Momo_08",
  );
});

const script = readFileSync(new URL("../public/invite-link.js", import.meta.url), "utf8");

function loadLink(hash) {
  const location = new URL("https://reader.test/app/?theme=light" + hash);
  const window = new EventTarget();
  const history = {
    state: {},
    replaceState(state, _title, url) {
      assert.equal(state, history.state);
      location.href = String(url);
    },
  };
  runInNewContext(script, {
    window,
    location,
    history,
    navigator: {},
    URL,
    URLSearchParams,
    Event,
    setTimeout() {},
  });
  assert.equal(location.href, "https://reader.test/app/?theme=light");
  return window;
}

test("take one-use Telegram links exactly once and scrub secrets from browser history before rendering", () => {
  const secret = "x".repeat(43);
  const page = loadLink("#tg-reset=" + secret);
  const { kind, code } = page.__audnextTakeTelegram();
  assert.equal(kind, "reset");
  assert.equal(code, secret);
  assert.equal(page.__audnextTakeTelegram(), undefined);
  assert.equal(loadLink("#tg-reset=" + secret + "&other=1").__audnextTakeTelegram().code, undefined);
  const ticket = loadLink("#tg-register=" + secret + "&tgWebAppData=a%3Db").__audnextTakeTelegram();
  assert.equal(ticket.proof.ticket, secret);
  assert.equal(ticket.proof.init_data, "a=b");
  assert.equal(
    loadLink("#tg-register=" + secret + "&tg-register=" + secret).__audnextTakeTelegram().proof,
    undefined,
  );
  const abandoned = loadLink("#tg-reset=" + secret);
  abandoned.dispatchEvent(new Event("pagehide"));
  assert.equal(abandoned.__audnextTakeTelegram(), undefined);
  assert.equal(loadLink("#tg-bind").__audnextTakeTelegram().kind, "bind");
  const invite = loadLink("#invite=ABCD");
  assert.equal(invite.__audnextTakeTelegram(), undefined);
  assert.equal(invite.__audnextTakeInviteLink(), "ABCD");
  assert.equal(invite.__audnextTakeInviteLink(), undefined);
});
