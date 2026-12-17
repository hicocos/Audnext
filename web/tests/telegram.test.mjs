import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { bindingCode, botLink, validBotToken } from "../src/lib/telegram.ts";

test("Telegram accepts grouped binding codes and limits bot links to fixed actions", () => {
  assert.equal(bindingCode(" abcd-2345 6efg "), "ABCD23456EFG");
  for (const value of ["ABCD-2345", "00OIL2345678", "abcd.23456EFG", "X".repeat(43), "中文"])
    assert.equal(bindingCode(value), "");
  assert.equal(botLink("fixture_bot", "bind"), "https://t.me/fixture_bot?start=bind");
  assert.equal(botLink("fixture_bot", "register"), "https://t.me/fixture_bot?start=register");
  const token = "4000000001:" + "a".repeat(31);
  assert(validBotToken(token));
  for (const value of [token + "/getMe", token + "?x", "invalid", "4503599627370496:" + "b".repeat(33)])
    assert(!validBotToken(value));
});

test("A registration ticket and Mini App data leave the URL before React boots and are taken once", () => {
  const script = readFileSync(new URL("../public/invite-link.js", import.meta.url), "utf8");
  const location = new URL("https://localhost/app/");
  const window = new EventTarget();
  const history = {
    state: null,
    replaceState(_state, _title, url) {
      location.href = url.href;
    },
  };
  const document = { querySelector: () => null };
  runInNewContext(script, {
    URL,
    URLSearchParams,
    Event,
    navigator: {},
    window,
    location,
    history,
    document,
    setTimeout: () => 1,
  });
  function enter(hash) {
    location.hash = hash;
    window.dispatchEvent(new Event("hashchange"));
    assert.equal(location.href, "https://localhost/app/");
  }
  const ticket = "A".repeat(43),
    init = "user=%7B%22id%22%3A456%7D&auth_date=123&hash=abc";
  enter("#tg-register=" + ticket + "&tgWebAppData=" + encodeURIComponent(init) + "&tgWebAppPlatform=ios");
  assert.equal(window.__audnextTakeInviteLink(), undefined);
  const draft = window.__audnextTakeTelegram();
  assert.equal(draft.proof.ticket, ticket);
  assert.equal(draft.proof.init_data, init);
  assert.equal(window.__audnextTakeTelegram(), undefined);
  for (const hash of [
    "#tg-register=bad",
    "#tg-register=" + ticket + "&tg-register=" + ticket,
    "#tg-register=" + ticket + "&tgWebAppData=",
  ]) {
    enter(hash);
    assert.equal(window.__audnextTakeTelegram().proof, undefined);
  }
  enter("#tg-register=" + ticket);
  enter("#invite=ABCD-2345-6EFG");
  assert.equal(window.__audnextTakeTelegram(), undefined);
  assert.equal(window.__audnextTakeInviteLink(), "ABCD-2345-6EFG");
  enter("#tg-bind");
  assert.equal(window.__audnextTakeTelegram().kind, "bind");
  enter("#tg-register=" + ticket);
  window.dispatchEvent(new Event("pagehide"));
  assert.equal(window.__audnextTakeTelegram(), undefined);
});
