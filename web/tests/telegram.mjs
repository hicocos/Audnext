import assert from "node:assert/strict";
import { testCommunity } from "./telegramCommunity.mjs";
import { telegramDemo, testMenu } from "./telegramMenu.mjs";
import { setTimeout as delay } from "node:timers/promises";

const widths = [320, 390, 768, 1280];
const bot = "audnext_test_bot";
const code = "ABCD23456EFG";

export async function testTelegramAuth({ page, button, check, origin, site }) {
  const pattern = "**/api/v1/auth/**";
  const ticket = "r".repeat(43);
  const init = "user=%7B%22id%22%3A123%7D&auth_date=123&hash=abc";
  const links = [];
  let committing = false,
    lateInvites = 0;
  const watch = (request) => links.push(request.url());
  page.on("request", watch);
  assert.equal(await page.getByText("首次绑定 Telegram").count(), 0);
  const logins = [],
    joins = [],
    checks = [],
    mails = [];
  const respond = async (route) => {
    const req = route.request();
    const method = new URL(req.url()).pathname.split("/").at(-1);
    const body = req.postData() ? req.postDataJSON() : undefined;
    if (method === "telegram") {
      checks.push(body);
      if (body.ticket !== ticket)
        return route.fulfill({
          status: 422,
          json: { code: "TELEGRAM_PROOF_INVALID", message: "链接已失效" },
        });
      return route.fulfill({
        json: {
          invited: true,
          username: "reader42",
          expires_at: new Date(Date.now() + 600000).toISOString(),
        },
      });
    }
    if (method === "registration-code") {
      mails.push(body);
      return route.fulfill({ status: 204 });
    }
    if (method === "invite" && committing) lateInvites++;
    if (method === "join") {
      joins.push(body);
      if (body.telegram?.code) {
        committing = true;
        await delay(550);
        committing = false;
      }
      return route.fulfill({
        status: 422,
        json: { code: "TELEGRAM_PROOF_INVALID", message: "绑定码已失效" },
      });
    }
    if (method === "login") {
      logins.push(body);
      if (body.username === "frozenreader") {
        return route.fulfill({
          status: 403,
          json: { code: "TELEGRAM_COMMUNITY_REQUIRED", message: "请先加入社群。" },
        });
      }
      return route.fulfill(
        body.telegram
          ? { status: 422, json: { code: "TELEGRAM_PROOF_INVALID", message: "绑定码已失效" } }
          : { status: 403, json: { code: "TELEGRAM_BINDING_REQUIRED", message: "请先绑定" } },
      );
    }
    return route.fallback();
  };
  await page.route(pattern, respond);
  site.telegram_bot = bot;
  site.registration_email_required = true;
  try {
    await page.goto(origin + "/app/#tg-register=" + ticket + "&tgWebAppData=" + encodeURIComponent(init));
    await page.getByRole("heading", { name: "完成注册" }).waitFor();
    assert.equal(page.url(), origin + "/app/");
    assert.equal(await page.locator("#auth-name").inputValue(), "reader42");
    assert(await page.locator("#auth-name").evaluate((el) => el.readOnly));
    assert.equal(await page.locator("#signup-invite, #auth-telegram").count(), 0);
    assert.deepEqual(checks.at(-1), { ticket, init_data: init });
    assert(!(await page.evaluate((t) => JSON.stringify([localStorage, sessionStorage]).includes(t), ticket)));
    await page.locator("#auth-pass").fill("local-fixture");
    await page.locator("#signup-email").fill("tg@example.invalid");
    await button("发送验证码").click();
    await page.getByText("验证码已发送", { exact: false }).waitFor();
    assert.deepEqual(mails.at(-1).telegram, checks.at(-1));
    await page.locator("#signup-code").fill("456123");
    await button("注册并绑定").click();
    await page.getByText("绑定码已失效").waitFor();
    assert.deepEqual(joins.at(-1).telegram, checks.at(-1));
    assert.equal(joins.at(-1).username, "reader42");
    assert.equal(joins.at(-1).invite, undefined);
    await check("Telegram 邀请注册与邮箱验证", widths);
    await page.goto(origin + "/app/#tg-register=" + "x".repeat(43));
    await page.getByText("无法继续注册").waitFor();
    assert.equal(await page.locator("#auth-pass").count(), 0);
    await button("返回登录").click();
    await page.locator("#auth-name").fill("frozenreader");
    await page.locator("#auth-pass").fill("local-fixture");
    await button("登录").click();
    const gate = page.getByRole("link", { name: "返回机器人检查加入状态" });
    await gate.waitFor();
    assert.equal(await gate.getAttribute("href"), "https://t.me/" + bot + "?start=menu");
    assert.equal(await page.locator("#auth-telegram").count(), 0);
    await page.locator("#auth-name").fill("reader42");
    await page.locator("#auth-pass").fill("local-fixture");
    await button("登录").click();
    await button("绑定并登录").waitFor();
    assert.equal(logins.at(-1).telegram, undefined);
    assert.equal(await page.locator("#auth-pass").inputValue(), "local-fixture");
    assert.equal(
      await page.getByRole("link", { name: "获取绑定码" }).getAttribute("href"),
      "https://t.me/" + bot + "?start=bind",
    );
    await page.locator("#auth-telegram").fill("abcd-2345-6efg");
    await button("绑定并登录").click();
    await page.getByText("绑定码已失效").waitFor();
    assert.deepEqual(logins.at(-1).telegram, { code });
    assert.equal(await page.locator("#auth-telegram").inputValue(), "");
    await check("未绑定账号与一次性绑定码", widths);
    await button("返回普通登录").click();
    await page.goto(origin + "/app/#tg-bind");
    await button("绑定并登录").waitFor();
    assert.equal(page.url(), origin + "/app/");
    await button("网页注册").click();
    await page.locator("#signup-invite").waitFor();
    await page.locator("#auth-telegram").fill(code);
    await page.locator("#auth-name").fill("direct42");
    await page.locator("#auth-pass").fill("local-fixture");
    await page.locator("#signup-email").fill("direct@example.invalid");
    await page.locator("#signup-code").fill("654321");
    await page.locator("#signup-invite").fill("F234ABCD5678");
    await page.locator("#signup-invite").press("Enter");
    await page.getByText("绑定码已失效").waitFor();
    assert.equal(joins.at(-1).telegram.code, code);
    assert.equal(joins.at(-1).invite, "F234ABCD5678");
    assert.equal(lateInvites, 0, "提交注册时应取消延迟的邀请码预检");
    assert(links.every((url) => !url.includes(ticket) && !url.includes(code)));
    site.telegram_registration = false;
    await page.reload();
    await button("网页注册").waitFor();
    assert.equal(await page.getByRole("link", { name: "Telegram 注册" }).count(), 0);
    await button("网页注册").click();
    await page.locator("#auth-telegram").waitFor();
    assert.equal(
      await page.getByRole("link", { name: "获取绑定码" }).getAttribute("href"),
      "https://t.me/" + bot + "?start=bind",
    );
    delete site.telegram_registration;
  } finally {
    delete site.telegram_bot;
    site.registration_email_required = false;
    page.off("request", watch);
    await page.unroute(pattern, respond);
    await page.goto(origin + "/");
    await button("使用邀请码注册").waitFor();
  }
}

export async function testTelegram({ page, button, go, check, site, id }) {
  const endpoint = "/api/v1/admin/telegram";
  const pattern = "**" + endpoint + "**";
  const secret = "4000000001:" + "x".repeat(35);
  const published = [];
  const blank = {
    ...telegramDemo(site),
    enabled: false,
    configured: false,
    revision: 1,
    key_available: true,
    readable: false,
    username: null,
    online: false,
    last_error: null,
    retry_at: null,
    commands: 0,
    sent: 0,
    bound: 0,
    unbound: 23,
    has_invites: false,
  };
  let settings = { ...blank },
    tests = 0,
    unlinked = 0;
  const writes = [];
  const respond = async (route) => {
    const req = route.request(),
      method = req.method();
    const url = new URL(req.url());
    assert(!url.href.includes(secret));
    const body = req.postData() ? req.postDataJSON() : null;
    const ok = (json) => route.fulfill({ json });
    if (url.pathname === endpoint + "/community" || url.pathname === endpoint + "/community/check") {
      const dry = url.pathname.endsWith("/check");
      assert.equal(method, dry ? "POST" : "PUT");
      assert.equal(body.revision, settings.revision);
      assert(!("enabled" in body));
      const { revision, confirm_freeze, confirm_delete, channel, group, ...data } = body;
      const community = {
        ...data,
        channel: { ...channel, chat_id: -1004000001234, title: "新书", url: "https://t.me/news" },
        group: { ...group, chat_id: -1006000001234, title: "书友群" },
      };
      if (dry) return ok({ community });
      if (channel.enabled) {
        assert(confirm_freeze && confirm_delete);
      }
      settings = {
        ...settings,
        community,
        revision: revision + 1,
        community_stats: { frozen: 2, pending: 1, deleting: 1, failed: 0 },
      };
      return ok(settings);
    }
    if (url.pathname === endpoint + "/menu") {
      assert.equal(method, "PUT");
      assert.equal(body.revision, settings.revision);
      assert.deepEqual(Object.keys(body).sort(), ["menu", "revision"]);
      published.push(body);
      settings = { ...settings, revision: settings.revision + 1, menu: body.menu };
      return ok(settings);
    }
    if (url.pathname === endpoint + "/test") {
      assert.deepEqual(body, { revision: settings.revision });
      tests++;
      return ok({ username: bot });
    }
    if (url.pathname === endpoint + "/bindings/" + id(41)) {
      assert.equal(method, "DELETE");
      unlinked++;
      return route.fulfill({ status: 204 });
    }
    assert.equal(url.pathname, endpoint);
    if (method === "GET") return ok(settings);
    assert.equal(body.revision, settings.revision);
    writes.push(body);
    if (method === "DELETE") {
      assert(!settings.enabled);
      settings = { ...blank, revision: settings.revision + 1 };
    } else {
      assert.equal(method, "PUT");
      settings = {
        ...settings,
        revision: settings.revision + 1,
        enabled: body.enabled,
        username: bot,
        configured: true,
        readable: true,
        online: body.enabled,
      };
    }
    if (settings.enabled) site.telegram_bot = bot;
    else delete site.telegram_bot;
    return ok(settings);
  };
  await page.route(pattern, respond);
  const members = "**/api/v1/admin/users?**";
  const users = (route) =>
    route.fulfill({
      json: [
        {
          user_id: id(42),
          username: "fixture_user",
          administrator: false,
          devices: 1,
          active_playback: 0,
          active_downloads: 0,
          grants: [],
          telegram_binding: unlinked ? null : id(41),
          telegram_frozen: !!unlinked,
        },
      ],
    });
  await page.route(members, users);
  try {
    assert.equal(await page.locator(".plugin-row").filter({ hasText: "Telegram" }).count(), 0);
    await go("admin/telegram");
    const toggle = page.getByRole("switch", { name: "强制绑定 Telegram" });
    const input = page.getByLabel("机器人令牌", { exact: true });
    await input.waitFor();
    assert.equal(await toggle.getAttribute("aria-checked"), "false");
    assert(await toggle.isDisabled());
    assert.equal(await input.getAttribute("type"), "password");
    await testMenu({ page, button, check, published });
    await input.fill("broken");
    await button("验证并保存").click();
    await page.getByText(/令牌格式有误/).waitFor();
    assert.equal(writes.length, 0);
    await check("后台 Telegram 初次配置", widths);
    await input.fill(secret);
    await button("验证并保存").click();
    await button("测试连接").click();
    await page.getByText(/连接正常/).waitFor();
    assert.equal(tests, 1);
    assert.deepEqual(writes[0], { enabled: false, revision: 2, token: secret });
    assert(
      !(await page.evaluate(
        (value) => JSON.stringify([document.body.innerText, localStorage, sessionStorage]).includes(value),
        secret,
      )),
    );
    await toggle.click();
    await page.getByText("23 个未绑定读者账号").waitFor();
    await button("取消").click();
    assert.deepEqual(writes.length, 1);
    await toggle.click();
    await button("确认开启").click();
    await button("复制链接").waitFor();
    assert.deepEqual(writes[1], { enabled: true, revision: 3, confirm_freeze: true, expected_unbound: 23 });
    assert.equal(await button("清除配置").count(), 0);
    await check("后台强制绑定已开启", widths);
    await button("已有账号").click();
    await page.getByRole("link", { name: "https://t.me/" + bot + "?start=bind" }).waitFor();
    await button("二维码").click();
    const qr = page.getByRole("dialog", { name: "绑定入口二维码" });
    await qr.waitFor();
    assert((await qr.locator("canvas").evaluate((el) => el.toDataURL().length)) > 1024);
    await check("Telegram 绑定入口二维码", [320, 1280]);
    await page.keyboard.press("Escape");
    await testCommunity({ page, button, check, get: () => settings });
    await readerPreferences({ page, check, go });
    await go("admin/users");
    await page.getByText("已绑定 Telegram").waitFor();
    await button("安全").click();
    await button("解除 Telegram 绑定").click();
    await button("确认解除 Telegram 绑定").click();
    await page.getByText("已冻结 · 待绑定 Telegram").waitFor();
    assert.equal(unlinked, 1);
    await go("admin/telegram");
    await toggle.click();
    await button("清除配置").click();
    await button("确认清除").click();
    await input.waitFor();
    assert.deepEqual(writes.slice(2), [{ enabled: false, revision: 6 }, { revision: 7 }]);
    assert(!site.telegram_bot);
  } finally {
    delete site.telegram_bot;
    await page.unroute(members, users);
    await page.unroute(pattern, respond);
  }
}

async function readerPreferences({ page, check, go }) {
  const who = "**/api/v1/me";
  const route = "**/api/v1/me/telegram";
  const identity = (intercept) =>
    intercept.fulfill({
      json: {
        username: "demo_reader",
        administrator: false,
        can_operate: false,
        can_scan: false,
        preferences: { theme: "system", font_size: 100 },
        limits: { device_limit: 10, playback_limit: 2, download_limit: 1 },
      },
    });
  let state = {
    username: bot,
    registered_at: "2026-01-01T02:00:00Z",
    subscribed: false,
    revision: 7,
    schedule: { lead_days: 3, hour: 9, end_hour: 20 },
  };
  const writes = [];
  const handle = (intercept) => {
    const request = intercept.request();
    if (request.method() === "PUT") {
      const body = request.postDataJSON();
      writes.push(body);
      state = { ...state, subscribed: body.subscribed };
    }
    return intercept.fulfill({ json: state });
  };
  await page.route(who, identity);
  await page.route(route, handle);
  try {
    await go("reader/personal?tab=security");
    await page.reload();
    const toggle = page.getByRole("switch", { name: "Telegram 到期提醒" });
    await toggle.waitFor();
    assert.equal(await toggle.getAttribute("aria-checked"), "false");
    assert.equal(
      await page.getByRole("link", { name: "@" + bot }).getAttribute("href"),
      "https://t.me/" + bot + "?start=menu",
    );
    await toggle.click();
    await page.getByText("已订阅 Telegram 到期提醒").waitFor();
    assert.equal(await toggle.getAttribute("aria-checked"), "true");
    await check("读者查看 Telegram 绑定并订阅提醒", [320, 390, 1280]);
    state = { ...state, schedule: null, revision: 8 };
    await page.reload();
    await page.getByText("提醒已暂停，仍可退订。").waitFor();
    await toggle.click();
    await page.getByText("已退订 Telegram 到期提醒").waitFor();
    await toggle.waitFor({ state: "detached" });
    assert.deepEqual(writes, [
      { revision: 7, subscribed: true },
      { revision: 8, subscribed: false },
    ]);
  } finally {
    await page.unroute(who, identity);
    await page.unroute(route, handle);
    await page.reload();
    await page.getByRole("button", { name: "修改密码" }).waitFor();
  }
}
