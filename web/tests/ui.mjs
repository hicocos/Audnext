import { testPagination } from "./pagination.mjs";
import { testBookDetail } from "./detail.mjs";
import { testMembership } from "./membership.mjs";
import { testRecords } from "./records.mjs";
/**
 * Isolated production-build browser checks. A loopback server serves only the
 * packaged inventory. Playwright fulfills every API request in memory.
 */
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { setTimeout as delay } from "node:timers/promises";
import { testOptics } from "./optics.mjs";
import { avatarTest } from "./avatar.mjs";
import { testPluginPackages } from "./pluginPackages.mjs";
import { testTelegram, testTelegramAuth } from "./telegram.mjs";
import { testAvatarSearch } from "./avatarSearch.mjs";
import { testEntityAvatars } from "./entityAvatars.mjs";
import { interactionTests } from "./interactions.mjs";
import { administration } from "./administration.mjs";
import { launchBrowser, serveBuild, waitForLayout } from "./browser.mjs";

const require = createRequire(import.meta.url);
const id = (n) => "10000000-0000-4000-8000-" + String(n).padStart(12, "0");
const avatar = avatarTest(id(5000));
const { server, origin, errors } = await serveBuild(avatar.respond);
const empty = { items: [], next_cursor: null };
const site = {
  name: "测试书库",
  registration_email_required: false,
  version: 1,
  announcement: "本周有新书入库。",
  help: "",
  contact: "",
  registration: "invite",
  maintenance: false,
  web_playback: true,
};
const identity = { user_id: id(1), device: { device_id: id(2) } };
const library = { library_id: id(3), name: "文学与历史".repeat(12), availability: "online" };
const book = {
  item_id: id(4),
  library_id: id(3),
  revision: 1,
  media_version_id: id(5),
  cover: null,
  availability: "available",
  status_reason: "available",
  title: "沿江而行 · " + "longTitle".repeat(24),
  authors: [{ id: id(6), name: "长姓名".repeat(65) }],
  narrators: [],
  aliases: [],
  tags: ["行记"],
  series: [],
  description: "<p>沿着<strong>江岸</strong>前行。</p><p>山间 &amp; 溪流</p>",
  favorite: false,
  permissions: { play: true, download: true, edit: false, publish: false },
  duration_ms: 1,
  timeline: { media_version_id: id(5), duration_ms: 1, tracks: null, chapters: [] },
};
const chapters = Array.from({ length: 1000 }, (_, i) => ({
  chapter_id: id(i + 20),
  title: "旅程 " + (i + 1),
  start_ms: i * 1000,
  end_ms: (i + 1) * 1000,
}));
const audioBook = {
  ...book,
  title: "山间小路",
  description: "山间小路\n第一站 < 第二站\n" + "内容简介。".repeat(72),
  bibliography: {
    subtitle: "在群山与溪流之间",
    publishedYear: "2025",
    publisher: "山间出版社",
    language: "und",
    genres: ["旅途见闻", "行记"],
    isbn: "9780123456789",
  },
  series: [{ id: id(7), name: "沿途风景", volume: null, sequence: "0.5" }],
  duration_ms: 1000000,
  timeline: {
    ...book.timeline,
    duration_ms: 1000000,
    tracks: [{ track_id: id(10), ordinal: 1, offset_ms: 0, duration_ms: 1000000, label: "正文" }],
    chapters,
  },
};
const overview = {
  accounts: { disabled: 0, enabled: 2 },
  activity: { active_playback_leases: 0, active_users: 0, listened_ms: 0, online: 1, window_seconds: 900 },
  as_of: "2026-01-01T04:05:06Z",
  backup: { state: "unknown" },
  content: {
    total: 1,
    ready: 0,
    without_audio: 1,
    hidden: 0,
    invalid: 0,
    missing: 0,
    playable: 0,
    playback_unavailable: 0,
    verified_versions: 1,
  },
  feedback_pending: 0,
  paused: false,
  queues: [],
  release: null,
  requests: { routes: {} },
  scan_roots: { total: 1, unbound: 0, interrupted: 0, offline: 0 },
  schema: 41,
  running: [],
  space: { track_store: { state: "unknown" } },
  worker_claiming: true,
};
const state = {
  signedIn: false,
  admin: false,
  access: true,
  hasLibraries: true,
  libraryPending: null,
  empty: false,
  audio: false,
  failProfile: false,
  failLibraries: false,
  font: 100,
  login: null,
};
const requests = [];
const interactions = interactionTests(id, audioBook);
const operations = administration({ id, identity, empty });
const card = {
  authors: ["长作者姓名".repeat(26)],
  narrators: ["演播者"],
  has_audio: false,
  favorite: false,
  completed: false,
  progress_ms: null,
  series_volume: null,
};
const longList = {
  collection_id: id(999),
  name: "长篇选集",
  revision: 1,
  items: Array.from({ length: 103 }, (_, i) => ({
    item_id: id(1000 + i), title: "书目 " + (i + 1), preview: { playable: false, has_audio: false },
  })),
};
let finishLogin;
const loginPending = new Promise((resolve) => {
  finishLogin = resolve;
});
async function api(route, url) {
  const path = url.pathname.slice("/api/v1".length);
  requests.push(path + url.search);
  if ((await interactions.respond(route, url, path)) !== false) return;
  const json = (data, status = 200) => route.fulfill({ status, json: data });
  const failure = () => json({ code: "SERVICE_UNAVAILABLE", message: "稍后重试" }, 503);
  const item = state.audio ? audioBook : book;
  const list = state.empty ? [] : [item];
  switch (path) {
    case "/site":
      if (!state.signedIn) await delay(220);
      return json(site);
    case "/auth/invite":
      assert.equal(route.request().method(), "POST");
      return route.fulfill({ status: 204 });
    case "/auth/registration-code":
      return json({ code: "EMAIL_RESTRICTED", message: "此邮箱不符合本站的邮箱限制，请换一个邮箱" }, 422);
    case "/auth/refresh":
      return state.signedIn ? json(identity) : json({ code: "UNAUTHENTICATED" }, 401);
    case "/auth/login":
      state.login = route.request().postDataJSON();
      await loginPending;
      state.signedIn = true;
      return json(identity);
    case "/me":
      if (state.failProfile) {
        state.failProfile = false;
        return failure();
      }
      return json({
        username: "reader".repeat(12),
        avatar_id: avatar.current(),
        limits: {
          device_limit: 20,
          playback_limit: 8,
          download_limit: 3,
          download_seconds: 300,
          scan_queue: 64,
          transcode_queue: 32,
          sync_batch: 100,
          admin_batch: 1,
        },
        administrator: state.admin,
        can_scan: state.admin,
        can_operate: state.admin,
        preferences: { theme: "system", font_size: state.font },
      });
    case "/me/presence":
      return route.fulfill({ status: 204 });
    case "/libraries":
      if (state.libraryPending) await state.libraryPending;
      if (state.failLibraries) {
        state.failLibraries = false;
        return failure();
      }
      return json({ ...empty, items: state.access ? [library] : [] });
    case "/me/library-home":
      return json({
        counts: { readable_items: list.length, in_progress_items: 0, completed_items: 0 },
        recently_added: list,
        continue_series: [],
      });
    case "/me/continue":
      return json(empty);
    case "/me/collections":
      if (url.searchParams.get("summary") === "true") {
        return json({ items: [{ ...longList, item_count: longList.items.length, items: [] }] });
      }
      if (url.searchParams.get("collection_id") === longList.collection_id) {
        return json({ items: [longList] });
      }
      // The service supplies a virtual queue even before the first write.
      return json({
        items: [
          { collection_id: "00000000-0000-0000-0000-000000000000", name: null, revision: 0, items: [] },
        ],
      });
    case "/me/shelf":
      return json({
        ...empty,
        items: [{ item: { ...item, card: { ...card, favorite: true } }, added_at: "2025-12-01T04:05:06Z" }],
      });
    case "/discovery/entities":
      if (url.searchParams.get("q") === "远方")
        return json({ ...empty, items: [{ entity_id: id(6), name: "远方作家", item_count: 11 }] });
      return json(empty);
    case "/me/shelf/" + book.item_id:
      assert(["PUT", "DELETE"].includes(route.request().method()));
      card.favorite = route.request().method() === "PUT";
      return route.fulfill({ status: 204 });
    case "/items": {
      const q = url.searchParams.get("q");
      const summary = url.searchParams.get("cards") === "true" ? { ...item, card } : item;
      if (q === "旧搜索") {
        await delay(850);
        return json({ ...empty, items: [{ ...item, title: "过期结果" }] });
      }
      if (q === "新搜索") return json({ ...empty, items: [{ ...item, title: "最新结果" }] });
      if (q === "未找到") return json(empty);
      const numbered = url.searchParams.get("include_total") === "true";
      if (url.searchParams.has("cursor"))
        return json({
          ...empty, items: [{ ...item, title: "第二页书目" }],
          ...(numbered && { current_page: 2, total_pages: 2 }),
        });
      return json({
        items: state.empty ? [] : [summary], next_cursor: state.empty ? null : "opaque+/=",
        ...(numbered && !state.empty && { current_page: 1, total_pages: 2 }),
      });
    }
    case "/items/" + item.item_id:
      return json(item);
    case "/items/" + item.item_id + "/progress":
      return json({ position: null, revision: 0 });
    case "/items/" + item.item_id + "/completion":
      return json({ completed: false, revision: 0 });
    case "/admin/operations":
      return json(overview);
    case "/me/listening":
    case "/admin/operations/listening": {
      const personal = path === "/me/listening";
      const days = Number(url.searchParams.get("days"));
      assert([1, 7, 30].includes(days) && url.searchParams.get("time_zone"));
      const series = Array.from({ length: days === 1 ? 5 : days }, (_, n) => ({
        label: days === 1 ? "0" + n + ":00" : "12/" + String(n + 1).padStart(2, "0"),
        listened_ms: 240_000 * (n + 1),
        listeners: personal ? 1 : n + 1,
        books: n + 1,
      }));
      return json({
        as_of: overview.as_of,
        days,
        time_zone: "UTC",
        series,
        start_date: "2025-12-01",
        previous_series: series.map((p, index) => ({
          label: days === 1 ? p.label : "11/" + String(31 - days + index).padStart(2, "0"),
          listeners: index ? 0 : personal ? 1 : 7,
          books: index ? 0 : 3,
          listened_ms: index ? 0 : 530000,
        })),
        previous_as_of: "2025-12-01T04:05:06Z",
        previous: { listeners: personal ? 1 : 7, books: 3, listened_ms: 530000 },
        totals: {
          listeners: personal ? 1 : series.length,
          books: series.length,
          listened_ms: series.reduce((n, s) => n + s.listened_ms, 0),
        },
        top: [
          {
            title: "上榜书目".repeat(12),
            item_id: id(90),
            library_id: id(5),
            listeners: personal ? 1 : 2,
            listened_ms: 480_000,
          },
        ],
      });
    }
    case "/admin/operations/attention":
      assert.equal(url.searchParams.get("kind"), "unrecorded");
      return json([{ library_id: id(5), name: "旅行", count: 1 }]);
    case "/admin/operations/queue":
      overview.paused = route.request().postDataJSON().paused;
      return json({ paused: overview.paused });
    case "/ops/maintenance":
      return json({
        state: "serving",
        migration_ready: true,
        worker_claiming: true,
        request_body_limit_bytes: 262144,
      });
    default:
      if (state.admin && path === "/admin/libraries" && !state.hasLibraries) return json(empty);
      if (state.admin && (await operations.respond(route, url, path))) return;
      errors.push("未覆盖的接口 " + path);
      return failure();
  }
}

let browser;
try {
  browser = await launchBrowser();
  const page = await browser.newPage({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    locale: "en-US", // The interface and validation should stay in Chinese.
    reducedMotion: "reduce",
    serviceWorkers: "block",
  });
  page.setDefaultTimeout(12_000);
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (/Content Security Policy|violates the following|Uncaught/.test(message.text()))
      errors.push(message.text());
  });
  await page.addInitScript({ path: require.resolve("axe-core/axe.min.js") });
  // WebKit's intercepted requests omit binary Blob data. Send avatar
  // requests to the isolated HTTP fixture to inspect the actual JPEG bytes.
  await page.route(
    (url) => url.origin !== origin || !/^\/api\/v1\/me\/avatar(?:\/|$)/.test(url.pathname),
    (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) {
        errors.push("跨域请求 " + url.origin);
        return route.abort();
      }
      return url.pathname.startsWith("/api/v1/") ? api(route, url) : route.continue();
    },
  );
  const button = (name) => page.getByRole("button", { name, exact: true });
  const go = (route) => page.goto(origin + "/app/#/" + route);
  const reload = () => page.reload({ waitUntil: "load" });
  const text = (label) => page.getByText(label, { exact: true }).first().waitFor();
  async function check(name, widths = [320, 390, 768, 1024, 1440]) {
    for (const width of widths) {
      await page.setViewportSize({ width, height: width === 320 ? 568 : 844 });
      await waitForLayout(page);
      const issues = await page.evaluate(() => {
        const doc = document.documentElement;
        const overflow = [doc, ...document.querySelectorAll("dialog[open],.dialog-panel > .glass-scroll")]
          .filter((el) => el.scrollWidth > el.clientWidth + 1)
          .map((el) => [el.tagName, el.scrollWidth, el.clientWidth]);
        const buttons = [...document.querySelectorAll(".bar-inner a,.bar-inner button,.bar-inner select")]
          .filter((el) => el.offsetWidth > 0)
          .map((el) => el.getBoundingClientRect());
        const collision = buttons.some((r, i) =>
          buttons
            .slice(i + 1)
            .some(
              (s) =>
                s.left < r.right - 2 && s.right > r.left + 2 && s.top < r.bottom - 2 && s.bottom > r.top + 2,
            ),
        );
        return { overflow, collision };
      });
      assert.deepEqual(
        issues,
        { overflow: [], collision: false },
        name + " " + width + "px " + JSON.stringify(issues),
      );
      if (width === widths[0] || width === widths.at(-1)) {
        const violations = await page.evaluate(async () =>
          (
            await window.axe.run(document, {
              runOnly: {
                type: "tag",
                values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"],
              },
            })
          ).violations.map((v) => [v.id, v.nodes[0].target, v.nodes[0].failureSummary]),
        );
        assert.deepEqual(violations, [], name + " " + width + "px " + JSON.stringify(violations));
      }
    }
    assert.deepEqual(errors, []);
    console.log("✓", name, widths.join("/"));
  }

  await page.goto(origin + "/");
  await button("使用邀请码注册").waitFor();
  assert.equal(await page.locator(".auth-tray .auth-orbit circle").count(), 116);
  assert.equal(await page.locator(".auth-tray .auth-emblem").count(), 1);
  assert.equal(
    await page.evaluate(() =>
      performance.getEntriesByType("resource").some((entry) => entry.name.includes("/images/listening")),
    ),
    false,
    "登录页不应预加载收听记录的插画",
  );
  assert.equal(await page.locator("html").getAttribute("lang"), "zh-CN");
  await check("中文光环登录");
  await testTelegramAuth({page,button,check,origin,site});
  await button("登录").click();
  await text("请填写账号");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "auth-name");
  await page.locator("#auth-name").fill("读者");
  await button("登录").click();
  await text("请填写密码");
  const expand = button("展开 2 条提示");
  await expand.tap();
  await button("收起提示").tap();
  await expand.waitFor();
  await expand.tap();
  await button("清空提示").tap();
  await page.locator(".toast-note").first().waitFor({ state: "detached" });
  assert(!state.login);
  const password = page.locator("#auth-pass");
  await password.fill("中文密码测试");
  await button("显示密码").click();
  assert.equal(await button("隐藏密码").getAttribute("aria-pressed"), "true");
  assert.equal(await password.getAttribute("type"), "text");
  assert.equal(await password.inputValue(), "中文密码测试");
  await button("隐藏密码").click();
  assert.equal(await password.getAttribute("type"), "password");
  assert.equal(await button("设备选项").count(), 0);
  assert.equal(await page.locator("#device-options, .site-announcement").count(), 0);
  await button("忘记密码？").waitFor();
  const code = "K".repeat(43);
  await page.goto(origin + "/app/#invite=" + code);
  await page.getByRole("heading", { name: "邀请注册" }).waitFor();
  assert(!page.url().includes(code) && requests.every((r) => !r.includes(code)));
  assert.equal(await page.locator("input[name=invite]").inputValue(), code);
  assert.equal(await page.locator("#auth-name").getAttribute("minlength"), "6");
  assert.equal(await page.locator("#auth-pass").getAttribute("minlength"), "6");
  assert.doesNotMatch(await page.locator(".auth-form").innerText(), /书库|服务天数|使用期限|角色组/);
  assert.equal(await page.locator("#signup-code").count(), 0);
  await text("邀请码有效");
  await check("延迟读取邀请策略", [320, 1440]);
  site.registration_email_required = true;
  await page.goto(origin + "/#invite=ABCD23456EFG");
  await page.locator("#signup-code").waitFor();
  assert.equal(await page.locator("#auth-name").getAttribute("required"), "");
  await page.locator("#auth-name").fill("reader");
  await page.locator("#auth-pass").fill("包含中文1234");
  await page.locator("#signup-email").fill("reader@example.invalid");
  await page.locator("#signup-code").fill("123456");
  await button("注册并登录").click();
  await text("密码不能包含中文");
  await button("发送验证码").click();
  await text("此邮箱不符合本站的邮箱限制，请换一个邮箱");
  assert.equal(await page.locator("#signup-code").inputValue(), "");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "signup-email");
  assert.doesNotMatch(await page.locator(".auth-form").innerText(), /书库|服务天数|使用期限|角色组/);
  await check("邮箱验证与邀请码同时启用", [320, 390, 1440]);
  site.registration_email_required = false;
  await button("返回登录").click();
  await button("忘记密码？").click();
  assert.equal(await page.locator("#auth-pass").getAttribute("minlength"), "9");
  await button("返回登录").click();
  await page.locator("#auth-name").fill("reader");
  await page.locator("#auth-pass").fill("only-a-local-fixture");
  state.failProfile = true;
  state.failLibraries = true;
  const submit = page.locator(".auth-submit");
  const size = () => submit.evaluate((el) => [el.offsetWidth, el.offsetHeight]);
  const before = await size();
  try {
    await button("登录").click();
    await submit.locator(".button-text").waitFor();
    assert.equal(await submit.getAttribute("aria-busy"), "true");
    assert.equal(await submit.locator(".button-text").textContent(), "正在登录");
    assert.deepEqual(await size(), before);
  } finally {
    finishLogin();
  }
  await button("重新加载").click();
  await button("重试加载书库").click();
  await page.locator(".spotlight h2").waitFor();
  await page.getByText(site.announcement, { exact: true }).waitFor();
  assert.deepEqual(Object.keys(state.login).sort(), ["device_name", "password", "transport", "username"]);
  assert.equal(state.login.transport, "web");
  assert.notEqual(state.login.device_name, "网页浏览器");
  assert.ok(state.login.device_name.length <= 64);
  assert.equal(await page.locator(".shelf-rail").count(), 0);
  const home = page.locator(".reader-home");
  assert.equal(await home.locator(".spotlight h2").textContent(), book.title);
  assert.equal(await home.locator(".home-grid").count(), 0, "只有一本书时不应重复展示顶部书目");
  assert.equal(await home.getByText("随便听听", { exact: true }).count(), 1);
  assert.equal(await home.getByRole("navigation", { name: "快捷浏览" }).count(), 0);
  assert.equal(await home.getByRole("link", { name: /^(找作者|演播者|收听历史)$/ }).count(), 0);
  assert.equal(await button("开始收听").count(), 0);
  await button("跳到主要内容").focus();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.activeElement?.tagName === "MAIN");
  await check("登录恢复和单本馆藏");
  assert.equal(await home.locator(".spot-description").textContent(), "沿着江岸前行。 山间 & 溪流");
  await interactions.menuAndBell({ page, check, button, text });
  await testOptics(page);
  // The hero and the detail page request the same book. Wait for the hero
  // to settle before navigating so "暂无音频" belongs to the detail page.
  await page.locator(".spotlight .spot-authors > span").first().waitFor();
  await go("reader/book/" + book.item_id);
  await page.locator(".spotlight").waitFor({ state: "detached" });
  await text("暂无音频");
  assert.equal(await button("下载音轨").count(), 0);
  assert.equal(await button("开始收听").count(), 0);
  assert.equal(await page.getByRole("tablist", { name: "书目内容" }).count(), 0);
  await button("加入书单").waitFor();
  await button("更多操作").click();
  const more = page.getByRole("dialog", { name: "更多操作" });
  await more.getByRole("button", { name: "反馈" }).waitFor();
  assert.equal(await more.getByText("复制链接").count(), 0);
  assert.equal(await more.getByText("管理此书目").count(), 0);
  assert.equal(await more.getByText("编辑书目元数据").count(), 0);
  await page.keyboard.press("Escape");
  await more.waitFor({ state: "detached" });
  await check("无音轨的书目");
  assert.equal(await page.locator(".synopsis strong").innerText(), "江岸");
  assert.equal(await button("展开全文").count(), 0);
  await go("reader/catalog");
  const results = page.getByRole("navigation", { name: "结果翻页" });
  await results.getByText("第 1 页，共 2 页", { exact: true }).waitFor({ state: "attached" });
  assert(await results.getByRole("button", { name: "上一页" }).isDisabled());
  await button("下一页").click();
  await text("第二页书目");
  assert.equal(await results.locator(".page-count > [aria-hidden]").textContent(), "第 2 / 2 页");
  assert(await results.getByRole("button", { name: "下一页" }).isDisabled());
  assert(requests.some((r) => r.includes("cursor=opaque%2B%2F%3D")));
  await button("上一页").click();
  await page.locator(".book-card").waitFor();
  const filter = button("筛选");
  await filter.focus();
  await page.keyboard.press("Enter");
  await page.getByRole("dialog", { name: "筛选书目" }).waitFor();
  await check("键盘可关闭的筛选弹窗", [320, 1440]);
  await page.keyboard.press("Escape");
  await page.getByRole("dialog", { name: "筛选书目" }).waitFor({ state: "detached" });
  assert(await filter.evaluate((el) => el === document.activeElement));
  const favorite = page.getByRole("button", { name: /^收藏《/ });
  await favorite.click();
  await page.getByRole("button", { name: /^取消收藏《/ }).waitFor();
  assert.equal(card.favorite, true);
  await page.getByRole("button", { name: /^取消收藏《/ }).click();
  await favorite.waitFor();
  assert.equal(card.favorite, false);
  await filter.click();
  const panel = page.getByRole("dialog", { name: "筛选书目" });
  await panel.getByLabel("收听状态", { exact: true }).selectOption("not_started");
  await panel.getByLabel("音频", { exact: true }).selectOption({ label: "暂无音频" });
  await button("全部作者").click();
  await panel.getByLabel("搜索作者名称").fill("远方");
  await panel.getByText("远方作家", { exact: true }).click();
  const applied = page.waitForRequest(
    (r) => new URL(r.url()).pathname === "/api/v1/items" && new URL(r.url()).searchParams.has("author_id"),
  );
  await button("应用筛选").click();
  const selected = new URL((await applied).url()).searchParams;
  await text("作者 · 远方作家");
  await favorite.waitFor();
  assert.equal(selected.get("author_id"), id(6));
  assert.equal(selected.get("has_audio"), "false");
  assert.equal(selected.get("listening"), "not_started");
  assert.equal(selected.get("cards"), "true");
  await check("书架卡片与组合筛选", [320, 768, 1440]);
  await interactions.explore({ page, button, go, text, check });
  await go("reader/entities/authors");
  await page.getByLabel("搜索作者名称").fill("远方");
  await text("远方作家");
  await check("作者名称检索", [320, 1440]);
  await testPagination({ page, go, id, check });
  await go("reader/search");
  const input = page.locator("[data-library-search]");
  const started = page.waitForRequest((r) => new URL(r.url()).searchParams.get("q") === "旧搜索");
  await input.fill("旧搜索");
  await started;
  await input.fill("新搜索");
  await text("最新结果");
  await delay(560);
  assert.equal(await page.getByText("过期结果").count(), 0);
  await input.fill("未找到");
  await text("没有找到匹配的书目");
  await button("清空关键词").click();
  await page.locator(".discovery-links").waitFor();
  assert.equal(await input.inputValue(), "");
  console.log("✓ 游标、搜索请求乱序和空结果恢复");

  // Change the server-side account state only on a fresh document. A hash
  // navigation followed by an immediate reload cancels the previous page's fetches.
  state.access = false;
  state.admin = true;
  state.hasLibraries = false;
  await page.goto(origin + "/#/reader");
  await text("目前暂无书库");
  assert.equal(await page.getByRole("link", { name: "前往新建书库" }).getAttribute("href"), "#/admin/jobs");
  assert.doesNotMatch(await home.innerText(), /权限|联系管理员/);
  await check("新部署尚未建库", [320, 390, 1366]);
  await button("重新检查书库").click();
  await text("仍未创建书库");
  state.hasLibraries = true;
  await button("重新检查书库").click();
  await text("当前账号还没有书库浏览权限。");
  assert.equal(await page.getByRole("link", { name: "前往账号与权限" }).getAttribute("href"), "#/admin/users");

  state.admin = false;
  const readerStart = requests.length;
  await reload();
  await text("暂无可访问的书库");
  await text("如果书库已创建，请联系管理员开通访问权限。");
  await check("无书库权限", [320, 1366]);
  const pending = Promise.withResolvers();
  state.libraryPending = pending.promise;
  const refresh = home.locator(".refresh-action");
  const countReads = () => requests.filter((path) => path.startsWith("/libraries?")).length;
  const reads = countReads();
  try {
    await button("重新检查权限").click();
    await refresh.locator(".animate-spin").waitFor();
    assert.equal(await refresh.getAttribute("aria-busy"), "true");
    assert.equal(await refresh.getAttribute("aria-disabled"), "true");
    assert.equal(await refresh.locator(".button-text").textContent(), "检查中");
    await refresh.evaluate((el) => el.click());
  } finally {
    state.libraryPending = null;
    pending.resolve();
  }
  await text("仍无可访问的书库");
  assert.equal(countReads(), reads + 1);
  assert(!requests.slice(readerStart).some((path) => path.startsWith("/admin/")));
  state.failLibraries = true;
  await button("重新检查权限").click();
  await text("暂时无法读取书库");
  await button("重试").click();
  await button("重新检查权限").waitFor();
  state.access = true;
  state.empty = true;
  await button("重新检查权限").click();
  await text("书库暂时是空的");
  await check("空书库", [320, 1366]);
  state.empty = false;
  site.announcement = "";
  state.font = 80;
  await page.setViewportSize({ width: 768, height: 900 });
  await reload();
  await page.locator(".spotlight h2").waitFor();
  assert.equal(await page.locator(".home-lead .site-announcement").count(), 0);
  if (await page.evaluate(() => matchMedia("(pointer: coarse)").matches)) {
    const sizes = await page
      .locator(".dock-track > a, .bar-tools .account-trigger, .spot-actions .button-icon, .spot-summary h2 a")
      .evaluateAll((buttons) => buttons.map((el) => Math.min(el.offsetWidth, el.offsetHeight)));
    assert.ok(sizes.length >= 6 && sizes.every((size) => size >= 44), "小字号下保留触控尺寸 " + sizes);
  }
  await check("小字号下的触控目标", [320, 768, 1024]);
  state.font = 150;
  await page.emulateMedia({ colorScheme: "dark" });
  await reload();
  await page.locator(".spotlight h2").waitFor();
  assert.equal(await page.locator("html").getAttribute("data-theme"), "dark");
  assert.equal(await page.evaluate(() => getComputedStyle(document.documentElement).fontSize), "24px");
  await check("深色与大字号");
  await go("reader/catalog");
  await favorite.waitFor();
  await check("大字号长名称卡片", [320, 390, 768, 1440]);
  await button("列表视图").click();
  await check("大字号长名称列表", [320, 390, 768, 1440]);
  await go("reader/book/" + book.item_id);
  await text("暂无音频");
  const creditToggle = page.locator(".detail-credits .detail-expand");
  assert.equal(await creditToggle.getAttribute("aria-expanded"), "true");
  assert.equal(await creditToggle.innerText(), "收起");
  await check("长书名与长作者名默认展开");
  await creditToggle.click();
  assert.equal(await creditToggle.getAttribute("aria-expanded"), "false");
  await check("收起书目信息", [320, 768]);
  await button("展开全部信息").click();
  await check("展开完整信息", [320, 768]);
  state.audio = true;
  site.web_playback = false;
  await reload();
  await text("本站暂未开放网页播放");
  await text("在群山与溪流之间");
  assert.match(await page.locator(".synopsis").innerText(), /^山间小路\n第一站 < 第二站\n/);
  await text("沿途风景 · 第 0.5 卷");
  // Older servers can still supply these values during a rolling update.
  assert.doesNotMatch(await page.locator(".detail-page").innerText(), /出版信息|山间出版社|旅途见闻|9780123456789|\bund\b/);
  await check("书籍副标题、卷序和旧版字段兼容", [320, 390, 1024]);
  const about = page.getByRole("tab", { name: "详情", exact: true });
  const chapterTab = page.getByRole("tab", { name: "章节", exact: true });
  assert.equal(await page.getByRole("tablist", { name: "书目内容" }).getByRole("tab").count(), 2);
  assert.equal(await about.getAttribute("aria-selected"), "true");
  await about.press("ArrowRight");
  assert.equal(await chapterTab.getAttribute("aria-selected"), "true");
  assert.equal(await page.locator("button.chapter").count(), 0);
  assert.equal(await page.locator(".chapter").count(), 40);
  await button("下一组章节").click();
  const chapterGroup = page.getByLabel("跳到章节组");
  assert.equal(await chapterGroup.inputValue(), "1");
  await chapterGroup.selectOption("24");
  assert.equal(await page.locator(".chapter-no").first().innerText(), "961");
  const chapterSearch = page.getByLabel("查找章节");
  await chapterSearch.fill("02");
  assert.equal(await page.locator(".chapter").count(), 1);
  assert.equal(await page.locator(".chapter-no").innerText(), "02");
  await chapterSearch.press("Escape");
  assert.equal(await page.locator(".chapter").count(), 40);
  await chapterSearch.fill("1000");
  assert.equal(await page.locator(".chapter").count(), 1);
  await about.click();
  await page.locator(".synopsis").waitFor();
  await chapterTab.click();
  assert.equal(await chapterSearch.inputValue(), "1000");
  await check("千章筛选和暂停网页播放");
  await interactions.downloads({ page, button });
  site.maintenance = true;
  site.web_playback = true;
  await reload();
  await text("站点维护中，暂时无法播放");
  assert.equal(await button("下载音轨").count(), 0);
  site.maintenance = false;
  await button("检查状态").click();
  await button("开始收听").waitFor();
  const sharePath = "reader/book/" + book.item_id + "?at_ms=62853&version=";
  await go(sharePath + id(9));
  await text("分享时的音频版本已不可用");
  await go(sharePath + book.media_version_id);
  await button("从 1:02 收听").waitFor();
  await check("分享位置与版本匹配，不自动播放", [320, 768, 1440]);
  await button("忽略此位置").click();
  assert(!page.url().includes("at_ms="));
  assert(!requests.some((r) => r.startsWith("/playback/")));
  await go("admin/overview");
  await page.waitForURL(/#\/reader$/);
  await page.locator(".spotlight .spot-authors > span").first().waitFor();
  assert(!requests.includes("/admin/operations"));
  state.admin = true;
  site.maintenance = false;
  await page.goto(origin + "/#/admin/overview");
  await text("运行状态");
  await text("收听趋势");
  await page.getByRole("slider", { name: "收听时长趋势" }).waitFor();
  await check("管理员总览和运行状态", [320, 390, 640, 768, 1024, 1280, 1440]);
  await page.getByRole("button", { name: /服务状态/ }).click();
  await page.getByText(/数据库迁移 · 已就绪/).waitFor();
  await button("关闭弹窗").click();
  await button("近 30 天").click();
  await page.locator(".plot-columns > div").nth(29).waitFor();
  await button("对比前 30 天").click();
  await page.locator(".plot-area .plot-prior").waitFor({ state: "attached" });
  await page.getByRole("button", { name: /听众/ }).click();
  const plot = page.getByRole("slider", { name: "听众趋势" });
  await plot.press("Home");
  await page.locator(".plot-caption").waitFor();
  assert.match(await plot.getAttribute("aria-valuetext"), /本期 12\/01.*1 人.*上期 11\/01.*7 人/);
  await button("切换为柱状图").press("Enter");
  await page.locator(".plot-columns > div > span:not(.plot-prior)").nth(29).waitFor();
  assert.equal(await page.locator(".plot-columns .plot-prior").count(), 30);
  // Large text and a width change must leave the active chart control reachable.
  await page.setViewportSize({ width: 320, height: 568 });
  await page.waitForFunction(() => {
    const active = document.activeElement;
    if (active?.getAttribute("aria-label") !== "切换为折线图") return false;
    const r = active.getBoundingClientRect();
    return active.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
  });
  const narrowReport = await page.evaluate(() => {
    const dates = [...document.querySelectorAll(".plot-columns small")]
      .filter((date) => date.offsetWidth)
      .map((date) => date.getBoundingClientRect());
    return {
      readable: [...document.querySelectorAll(".metric-name,.stat-delta")].every(
        (el) =>
          el.scrollWidth <= el.clientWidth + 1 &&
          el.clientHeight < 2 * parseFloat(getComputedStyle(el).lineHeight),
      ),
      aligned: dates.length >= 2 && dates.every((r, i) => !i || dates[i - 1].right <= r.left),
    };
  });
  assert.deepEqual(narrowReport, { readable: true, aligned: true });
  await check("收听对比以斜纹区分上期", [320, 390, 1440]);
  await button("切换为折线图").click();
  await page.locator(".plot-area").waitFor();
  await button("查看收听明细").click();
  const reportTable = page.getByRole("dialog", { name: "收听明细" });
  await reportTable.getByRole("table").waitFor();
  assert.equal(await reportTable.locator("tbody tr").count(), 30);
  await reportTable.getByRole("button", { name: "前 30 天" }).click();
  await reportTable.locator("tbody").getByText("11/01", { exact: true }).waitFor();
  await reportTable.getByRole("button", { name: "近 30 天" }).click();
  await reportTable.locator("tbody").getByText("12/01", { exact: true }).waitFor();
  await check("收听明细和同期汇总", [320, 390, 1440]);
  await button("关闭弹窗").focus();
  await page.keyboard.press("Tab");
  const scrollBody = reportTable.getByRole("region", { name: "收听明细" });
  assert(await scrollBody.evaluate((body) => body === document.activeElement));
  await page.keyboard.press("PageDown");
  await page.waitForFunction(() => document.querySelector("dialog[open] [role=region]")?.scrollTop > 0);
  const [csv] = await Promise.all([page.waitForEvent("download"), button("导出 CSV").click()]);
  assert.match(csv.suggestedFilename(), /30天[.]csv$/);
  const rows = (await readFile(await csv.path(), "utf8")).trim().split("\r\n");
  assert.equal(rows.length, 63);
  assert.match(rows[1], /2025-12-01,UTC,240,1,1/);
  assert.match(rows[31], /本期.*30,30,本期$/);
  assert.match(rows[32], /2025-11-01,UTC,530,7,3,上期$/);
  assert.match(rows.at(-1), /上期.*530,7,3,上期$/);
  await csv.delete();
  await button("关闭弹窗").click();
  await button("今天").click();
  await page.locator(".plot-columns small").filter({ hasText: "04:00" }).waitFor({ state: "attached" });
  await button("管理队列").click();
  await button("暂停任务领取").click();
  await button("确认暂停").click();
  await button("恢复任务领取").waitFor();
  assert.equal(overview.paused, true);
  await button("恢复任务领取").click();
  await button("确认恢复").click();
  await button("暂停任务领取").waitFor();
  assert.equal(overview.paused, false);
  await button("关闭弹窗").click();
  await page.getByRole("button", { name: /暂无音频/ }).click();
  await page.getByRole("dialog").getByRole("link", { name: /旅行/ }).waitFor();
  await button("关闭弹窗").click();
  await operations.test({ page, button, go, check, text });
  await testPluginPackages({ page, button, go, check, text, site, id });
  await testTelegram({ page, button, go, check, site, id });
  await testRecords({ page, go, button, check, id, book: audioBook });
  await go("reader/personal");
  await page.getByText("我的收听", { exact: true }).waitFor();
  await page.locator(".personal-listening .plot-columns > div").nth(6).waitFor();
  await button("近 30 天").click();
  await page.locator(".personal-listening .plot-columns > div").nth(29).waitFor();
  await check("我的收听和账户概览", [320, 390, 768, 1440]);
  await page.locator(".personal-listening").getByRole("link", { name: "收听历史" }).click();
  await page.waitForURL(/collections[?]tab=recent/);
  await page.locator(".personal-listening").waitFor({ state: "detached" });
  await testMembership({ page, go, button, text, check, id });
  // The membership fixture ends with a reload. Navigate through the mounted
  // reader's link instead of racing that reload with a second navigation.
  await page.getByRole("link", { name: /^收藏(与书单)?$/ }).click();
  await page.getByRole("heading", { name: "已收藏的书" }).waitFor({ state: "attached" });
  await check("收藏列表及操作", [320, 390, 1024]);
  await page.getByRole("link", { name: "队列", exact: true }).click();
  await text("收听队列还是空的");
  await button("添加书目").waitFor();
  await check("空队列提供添加书目入口", [320, 1024]);
  await page.getByRole("link", { name: "书单", exact: true }).click();
  await text("共 103 本");
  const pager = page.getByRole("navigation", { name: "书单翻页" });
  assert.equal(await pager.locator(".page-count > [aria-hidden]").textContent(), "第 1 / 3 页");
  await pager.getByRole("button", { name: "下一页" }).click();
  await text("书目 51");
  await pager.getByRole("button", { name: "下一页" }).click();
  await text("书目 103");
  assert.equal(await pager.locator(".page-count > [aria-hidden]").textContent(), "第 3 / 3 页");
  assert.equal(await page.locator(".list-entries > li").count(), 3);
  assert.equal(await pager.getByRole("button", { name: "下一页" }).isDisabled(), true);
  assert.equal(await button("添加书目").isEnabled(), true);
  await check("超过百本的书单按页编辑", [320, 390, 1024]);
  await go("reader/downloads");
  await button("清空记录").waitFor();
  await check("已下载音轨和释放名额入口", [320, 390, 1024]);
  await button("清空记录").click();
  await button("取消").click();
  await button("清空记录").click();
  await page
    .getByRole("dialog", { name: "清空下载记录" })
    .getByRole("button", { name: "清空", exact: true })
    .click();
  await page.getByText("暂无下载记录", { exact: true }).waitFor();
  await page.getByText(/同时可下载 3 项/).waitFor();
  await check("下载空页和有效下载限额", [320, 390, 1024]);
  await avatar.test({ page, button, go, check });
  await testEntityAvatars({ page, go, button, check, id, state });
  await testAvatarSearch({ page, go, check, id, state });
  await testBookDetail({ page, go, button, check, id, book: audioBook });
  assert.deepEqual(errors, []);
} catch (error) {
  if (errors.length) console.error(errors);
  throw error;
} finally {
  await browser?.close();
  server.close();
}
