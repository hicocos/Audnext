/** Browser checks with delayed responses and real same-origin storage events. */
import assert from "node:assert/strict";
import { launchBrowser, serveBuild } from "./browser.mjs";
import { appliedReceipt } from "./receipt.mjs";
import { testVisibleRefresh } from "./visibility.mjs";

const id = (n) => "13000000-0000-4000-8000-" + String(n).padStart(12, "0");
const identity = { user_id: id(1), device: { device_id: id(2) } };
const scope = identity.user_id + ":" + identity.device.device_id;
const library = { library_id: id(3), name: "沿江书库", availability: "online" };
const version = id(4);
const unavailableCover = "/media/" + version + "/covers/" + id(32);
const books = Array.from({ length: 14 }, (_, i) => ({
  item_id: id(i + 10),
  library_id: library.library_id,
  title: ["沿江而行", "在山间"][i] ?? "小路 " + i,
  media_version_id: version,
  duration_ms: 60_000,
  cover: i === 1 ? { url: "/api/v1/media/" + version + "/covers/" + id(30) } : null,
  availability: "available",
  authors: [{ id: id(31), name: "旅人" }],
  card: { authors: ["旅人"], narrators: [], has_audio: true, favorite: false, progress_ms: null },
}));
const recent = books[0];
books[2].cover = { url: "/api/v1" + unavailableCover };
const position = { media_version_id: version, book_ms: 10000, track_ms: 10000, track_id: id(40) };
const timeline = {
  media_version_id: version,
  duration_ms: 60000,
  chapters: [],
  tracks: [{ track_id: id(40), ordinal: 1, duration_ms: 60000, offset_ms: 0, label: "正文" }],
};
const requests = [];
const session = {
  item_id: recent.item_id,
  session_id: id(50),
  branch_id: id(51),
  device_id: identity.device.device_id,
  media_version_id: version,
};
const paused = { ...session, session_id: id(52), branch_id: id(53) };
const finished = { ...session, session_id: id(54), branch_id: id(55) };
const batch = {
  batch_id: id(56),
  branch_id: finished.branch_id,
  base_revision: 3,
  events: [
    {
      event_id: id(57),
      item_id: recent.item_id,
      device_id: finished.device_id,
      session_id: finished.session_id,
      media_version_id: version,
      sequence: 1,
      action: "stop",
      position,
      client_at: "2026-03-08T10:20:00.000Z",
    },
  ],
};
const receiptPath = "/sync/batches/" + batch.batch_id;
const branch = "audnext:playback:" + scope + ":branch:";
const resume = Promise.withResolvers();
const info = Promise.withResolvers();
const favorite = Promise.withResolvers();
const styles = Promise.withResolvers();
let signedIn = false;
let refreshFails = false;
let refreshHold;
let catalogHold;
let fontSize = 100;
let unread = 2;
let thumbnailBusy = true;
const count = (path) => requests.filter((entry) => entry === path).length;

async function respond(path, req, res) {
  requests.push(path);
  const send = (json, status = 200) =>
    res
      .writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" })
      .end(JSON.stringify(json));
  const ok = () => res.writeHead(204).end();
  if (path.startsWith("/media/")) {
    if (thumbnailBusy && path.startsWith(unavailableCover + "/"))
      return send({ code: "SERVICE_UNAVAILABLE" }, 503);
    return res
      .writeHead(200, { "Content-Type": "image/svg+xml", "Cache-Control": "private, no-cache" })
      .end(
        '<svg xmlns="http://www.w3.org/2000/svg" width="360" height="480"><rect width="360" height="480" fill="#594e37"/></svg>',
      );
  }
  switch (path) {
    case "/site":
      return send({
        name: "沿江书库",
        registration: "invite",
        maintenance: false,
        web_playback: true,
        announcement: "",
        contact: "",
        help: "",
        version: 1,
      });
    case "/auth/refresh":
      if (refreshFails) return send({ code: "SERVICE_UNAVAILABLE" }, 503);
      if (refreshHold) await refreshHold.promise;
      return signedIn ? send(identity) : send({ code: "UNAUTHENTICATED" }, 401);
    case "/auth/logout":
      signedIn = false;
      return ok();
    case "/me":
      return send({ username: "读者", preferences: { theme: "system", font_size: fontSize } });
    case "/me/presence":
      return ok();
    case "/libraries":
      return send({ items: [library], next_cursor: null });
    case "/me/notifications/summary":
      return send({ unread, items: [] });
    case "/me/library-home": {
      const limit = new URL(req.url, "http://localhost").searchParams.get("recent_limit");
      return send({
        counts: { readable_items: books.length, in_progress_items: 1, completed_items: 0 },
        recently_added: books.slice(0, Number(limit ?? 10)),
        continue_series: [],
      });
    }
    case "/me/continue":
      await resume.promise;
      return send({
        items: [
          {
            title: recent.title,
            item_id: recent.item_id,
            position,
            revision: 3,
            preview: { duration_ms: 60000, playable: true, version_matches: true, has_audio: true },
          },
        ],
        next_cursor: null,
      });
    case "/items/" + recent.item_id:
      await info.promise;
      return send({
        ...recent,
        timeline,
        revision: 1,
        narrators: [],
        series: [],
        tags: [],
        aliases: [],
        permissions: { play: true, download: false },
        favorite: recent.card.favorite,
      });
    case "/items": {
      const snapshot = structuredClone(books);
      if (catalogHold) await catalogHold.promise;
      return send({ items: snapshot, next_cursor: null });
    }
    case "/me/shelf/" + recent.item_id:
      await favorite.promise;
      recent.card.favorite = req.method === "PUT";
      return ok();
    case "/playback/sessions/" + session.session_id + "/close":
      assert.equal(req.method, "POST");
      return send({ ...session, state: "closed" });
    case receiptPath:
      assert.equal(req.method, "GET");
      if (count(path) === 1) {
        res.setHeader("Retry-After", "1");
        return send({ code: "SERVICE_UNAVAILABLE" }, 503);
      }
      return send(appliedReceipt(batch, 4));
    default:
      throw new Error("意外请求 " + path);
  }
}

const { server, origin, errors } = await serveBuild(respond);
const browser = await launchBrowser();
try {
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 },
    reducedMotion: "reduce",
    serviceWorkers: "block",
  });
  const page = await context.newPage();
  page.setDefaultTimeout(10_000);
  page.on("pageerror", (e) => errors.push(e.message));
  const button = (name) => page.getByRole("button", { name, exact: true });
  const assets = [];
  page.on("request", (req) => {
    const url = new URL(req.url());
    if (url.pathname.startsWith("/assets/")) assets.push(url.pathname.split("/").at(-1));
  });
  await page.addInitScript(() => {
    const key = Storage.prototype.key;
    window.storageScans = 0;
    Storage.prototype.key = function (i) {
      if (this === localStorage) window.storageScans++;
      return key.call(this, i);
    };
  });

  await page.route(/\/index-[\w-]+\.js$/, (route) => route.abort(), { times: 1 });
  await page.goto(origin + "/app/#/reader");
  await page.locator("#app-boot").waitFor();
  await button("重新加载").click();
  await button("登录").waitFor();
  assert(page.url().endsWith("#/reader"));
  console.log("✓ 入口脚本丢失可重新加载，并保留原始路由");
  assert(
    !assets.some((name) =>
      /SignedInApp|Registration|MembershipRenewalCard|AdminShell|dock-lens|control-lens/.test(name),
    ),
  );
  // Block the preload as well as a subsequent dynamic import.
  await page.route(/\/Registration-[\w-]+\.js$/, (route) => route.abort());
  await button("使用邀请码注册").click();
  await page.getByRole("alert").filter({ hasText: "表单加载失败" }).waitFor();
  await button("返回登录").click();
  await button("登录").waitFor();
  console.log("✓ 注册组件暂时不可用时仍能返回登录");
  signedIn = true;
  const css = /\/SignedInApp-[\w-]+\.css$/;
  await page.route(css, async (route) => {
    await styles.promise;
    await route.continue();
  });
  const bundle = page.waitForResponse(/\/SignedInApp-[\w-]+\.js$/);
  // Firefox can hold the load event until dynamically inserted CSS resolves.
  // Inspect the mounted document while that stylesheet is deliberately pending.
  await page.reload({ waitUntil: "commit" });
  await (await bundle).finished();
  await page.waitForFunction(() =>
    performance.getEntriesByType("resource").some((r) => r.name.endsWith("/me")),
  );
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
  );
  assert.equal(await page.locator(".site-shell").count(), 0, "样式未加载完成时不能提前显示无样式的导航");
  styles.resolve();
  await page.locator(".library-counts b").first().getByText("14", { exact: true }).waitFor();
  assert.equal(
    requests.filter((p) => p.startsWith("/items/")).length,
    0,
    "慢速续听不应触发临时推荐的详情请求",
  );
  assert(!assets.some((name) => /AdminShell|SearchExplorer|ExpandedPlayer/.test(name)));
  assert(
    await page
      .locator(".library-counts")
      .evaluate((counts) => counts.getBoundingClientRect().top >= innerHeight),
    "续听尚未返回时，手机页尾的统计不能提前出现在首屏",
  );
  resume.resolve();
  await page.locator(".spot-progress").waitFor();
  assert.equal(await page.locator(".spot-actions a").count(), 0);
  assert.equal(await page.locator(".spot-actions [aria-busy=true]").count(), 1);
  info.resolve();
  await button("继续收听").waitFor();
  assert(
    await page
      .locator(".reader-brand .wordmark > span")
      .evaluate((name) => name.scrollWidth <= name.clientWidth + 1),
    "手机端应能完整显示四字书房名",
  );
  assert.deepEqual(
    requests.filter((p) => p.startsWith("/items/")),
    ["/items/" + recent.item_id],
  );
  await page.unroute(css);
  console.log("✓ 入口按需下载，等待路由样式，慢速续听只读取最终书目的详情");

  const arrivals = page.getByRole("region", { name: "最近入库" });
  await arrivals.getByRole("heading", { name: "最近入库" }).waitFor();
  await arrivals.getByRole("link", { name: "全部 14 本" }).waitFor();
  const cards = arrivals.locator("a.book-card");
  assert.deepEqual(
    await cards.evaluateAll((nodes) => nodes.map((node) => node.title)),
    books.slice(1, 13).map((book) => book.title),
    "排除顶部续听书目后仍应保留按入库顺序排列的 12 本书",
  );
  assert.deepEqual(
    await cards.evaluateAll((nodes) => {
      const rows = Object.groupBy(nodes, (node) => node.offsetTop);
      return Object.values(rows).map((row) => row.length);
    }),
    [3, 3, 3, 3],
    "手机端最近入库应完整显示四行",
  );

  // Hold the retry response to verify that pending feedback never claims success.
  const shelf = "**/api/v1/me/shelf/" + recent.item_id;
  const retryResponse = Promise.withResolvers();
  const writes = [];
  await page.route(shelf, async (route) => {
    writes.push(route.request().method());
    if (writes.length === 1) return route.fulfill({ status: 503, json: { code: "SERVICE_UNAVAILABLE" } });
    if (writes.length === 2) await retryResponse.promise;
    return route.fulfill({ status: 204 });
  });
  const heart = page.locator(".spot-actions .favorite-action");
  const receipt = page.locator('.toast-note[data-type="success"]');
  await heart.click();
  const retry = page.locator(".toast-retry");
  await retry.waitFor();
  assert(await retry.evaluate((el) => el.clientHeight >= 44 && el.clientWidth >= 44));
  await retry.press("Enter");
  await page.locator('.toast-note[data-type="loading"]').waitFor();
  assert(await heart.evaluate((node) => document.activeElement === node), "键盘重试后焦点应回到原按钮");
  await heart.evaluate((node) => node.click());
  assert.equal(await heart.getAttribute("aria-pressed"), "false");
  assert.equal(await receipt.count(), 0);
  retryResponse.resolve();
  await receipt.getByText("已加入收藏").waitFor();
  assert.equal(await receipt.getByRole("button").count(), 0);
  assert(
    await receipt.evaluate((el) => {
      const rect = el.getBoundingClientRect();
      const dock = document.querySelector(".liquid-dock-fixed").getBoundingClientRect();
      const x = rect.left + rect.width / 2;
      const underneath = document.elementFromPoint(x, rect.top + rect.height / 2);
      return (
        Math.abs(x - innerWidth / 2) < 1 &&
        Math.abs(dock.top - rect.bottom - 16) < 1 &&
        rect.width < innerWidth * 0.6 &&
        underneath &&
        !el.contains(underneath)
      );
    }),
    "首页确认提示应紧凑居中、避开底栏并允许点击穿透",
  );
  await receipt.waitFor({ state: "detached", timeout: 3200 });
  await heart.click();
  await receipt.getByText("已取消收藏").waitFor();
  await heart.click();
  await receipt.getByText("已加入收藏").waitFor();
  assert.equal(await receipt.count(), 1, "连续收藏操作只保留最新反馈");
  assert.deepEqual(writes, ["PUT", "PUT", "DELETE", "PUT"]);
  await page.unroute(shelf);
  console.log("✓ 收藏失败可重试，确认前不更新爱心，底部提示不会堆叠或拦截点击");

  const bell = button("站内消息，2 条未读");
  await bell.click();
  await button("关闭消息").click();
  await bell.click();
  await button("关闭消息").click();
  assert.equal(count("/me/notifications/summary"), 1, "快速重开应复用刚收到的消息摘要");
  unread = 0;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("audnext:notice-read")));
  await button("站内消息").waitFor();
  assert.equal(count("/me/notifications/summary"), 2, "消息状态变化应立即失效");
  console.log("✓ 消息摘要短时复用与已读后即时失效");

  await page.getByRole("link", { name: "书架", exact: true }).click();
  await button("收藏《沿江而行》").waitFor();
  assert(!assets.some((name) => /SearchExplorer/.test(name)), "书架筛选不应载入多来源搜索");
  await page.setViewportSize({ width: 1440, height: 900 });
  const nav = page.getByRole("navigation", { name: "读者导航" });
  const missingCard = 'a.book-card[title="小路 2"]';
  const missing = page.locator(missingCard);
  await missing.scrollIntoViewIfNeeded();
  await missing.locator(".book-jacket, img").first().waitFor();
  await page.waitForLoadState("networkidle");
  assert(requests.some((path) => path.startsWith(unavailableCover + "/")));
  assert.equal(count(unavailableCover), 0, "缩略图服务繁忙时书架不能自动下载原图");
  await missing.locator(".book-jacket").waitFor();
  thumbnailBusy = false;
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  // WebKit can abort decode() while the new lazy image is still selecting
  // its responsive source. Wait for the actual thumbnail, then verify decoding.
  await page.waitForFunction((selector) => {
    const image = document.querySelector(selector);
    return image?.complete && image.naturalWidth > 0;
  }, missingCard + " img");
  await missing.locator("img").evaluate((image) => image.decode());
  assert.equal(count(unavailableCover), 0);
  console.log("✓ 书架缩略图异常时显示文字封面，恢复连接后重新读取缩略图");
  const add = button("收藏《沿江而行》");
  const remove = button("取消收藏《沿江而行》");
  await add.click();
  await add.evaluate((node) => node.click());
  favorite.resolve();
  await remove.waitFor();
  assert.equal(count("/me/shelf/" + recent.item_id), 1);
  const toast = page.locator(".toast-note").first();
  await toast.waitFor();
  assert(
    await toast.evaluate(
      (el) =>
        el.getBoundingClientRect().top > document.querySelector(".site-bar").getBoundingClientRect().bottom,
    ),
    "收藏反馈不能遮住页头导航",
  );
  await button("列表视图").click();
  await remove.waitFor();
  await button("封面墙").click();
  await remove.waitFor();
  await remove.click();
  await add.waitFor();
  const images = page.locator(".wall-tile").nth(1).locator("img");
  await images.first().waitFor();
  const chosen = await images.evaluateAll(async (nodes) => {
    await Promise.all(nodes.map((img) => img.decode()));
    return nodes.map((img) => img.currentSrc);
  });
  assert.equal(chosen.length, 2);
  assert.equal(chosen[0], chosen[1], "封面与背景应选择同一个缩略图");
  await button("封面视图").click();
  await add.waitFor();
  assert.equal(count("/items"), 1, "布局切换不应重复读取书架");
  assert.equal(count("/me/shelf/" + recent.item_id), 2);
  console.log("✓ 收藏防连点，三种布局共享确认结果，封面墙复用缩略图");

  catalogHold = Promise.withResolvers();
  const catalogReload = page.waitForRequest(/\/api\/v1\/items\?/);
  const oldPage = page.waitForResponse(/\/api\/v1\/items\?/);
  await page.evaluate(
    (item) => window.dispatchEvent(new CustomEvent("audnext:progress-saved", { detail: item })),
    recent.item_id,
  );
  await catalogReload;
  await add.click();
  await remove.waitFor();
  catalogHold.resolve();
  await (await oldPage).finished();
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
  );
  assert.equal(await remove.count(), 1, "先发出的进度刷新不能回滚后来已确认的收藏");
  recent.card.favorite = false;
  await page.evaluate(
    (item) => window.dispatchEvent(new CustomEvent("audnext:progress-saved", { detail: item })),
    recent.item_id,
  );
  await add.waitFor();
  console.log("✓ 刷新与收藏并发时，已写入的收藏状态不会回滚");

  const idle = await page.evaluate(() => window.storageScans);
  await page.waitForTimeout(3800);
  assert.equal(await page.evaluate(() => window.storageScans), idle, "没有进度时不应周期性扫描本地存储");
  const sibling = await context.newPage();
  // An inert same-origin document ensures only the original tab can drain the draft.
  await sibling.route(origin + "/app/", (route) =>
    route.fulfill({ contentType: "text/html", body: '<link rel="icon" href="data:,">' }),
  );
  await sibling.goto(origin + "/app/");
  await sibling.evaluate(
    ({ branch, session, paused, finished, batch }) => {
      localStorage.setItem(branch + "damaged", "{");
      localStorage.setItem(
        branch + "invalid",
        JSON.stringify({
          session: { ...session, branch_id: "invalid" },
          queued: [null],
          next: 2,
          base: 0,
        }),
      );
      localStorage.setItem(
        branch + paused.branch_id,
        JSON.stringify({
          session: paused,
          queued: [],
          next: 1,
          base: 0,
        }),
      );
      localStorage.setItem(
        branch + session.branch_id,
        JSON.stringify({
          session,
          queued: [],
          next: 1,
          base: 0,
          finished: true,
          closed: false,
        }),
      );
      localStorage.setItem(
        branch + finished.branch_id,
        JSON.stringify({
          session: finished,
          queued: batch.events,
          batch,
          next: 2,
          base: 3,
          finished: true,
          closed: true,
        }),
      );
    },
    { branch, session, paused, finished, batch },
  );
  await page.bringToFront();
  await page.waitForFunction((key) => !localStorage.getItem(key), branch + session.branch_id);
  assert.equal(count("/playback/sessions/" + session.session_id + "/close"), 1);
  assert.equal(await page.evaluate((key) => localStorage.getItem(key), branch + "damaged"), "{");
  assert(await page.evaluate((key) => localStorage.getItem(key) !== null, branch + "invalid"));
  assert(
    await sibling.evaluate(
      (key) => navigator.locks.request(key, { ifAvailable: true }, (lock) => !!lock),
      branch + paused.branch_id,
    ),
    "已确认的暂停会话不能被闲置标签页占用",
  );
  console.log("✓ 闲置时停止扫描，跨标签页唤醒，损坏草稿不阻塞其他会话回收");
  await page.waitForFunction(
    (key) => JSON.parse(localStorage.getItem(key))?.batchRetry,
    branch + finished.branch_id,
  );
  await page.waitForFunction((key) => !localStorage.getItem(key), branch + finished.branch_id);
  assert.equal(count(receiptPath), 2);
  assert.equal(count("/sync/batches"), 0);
  console.log("✓ 已提交的进度批次遇到 503 只重查收据，确认后移除，不重复提交");

  fontSize = 150;
  await page.setViewportSize({ width: 768, height: 900 });
  // Load the new profile with one document navigation. A hash-only change
  // followed immediately by reload cancels the very requests under test.
  await page.goto(origin + "/app/?font=150#/reader");
  await button("继续收听").waitFor();
  const visible = await page
    .locator(".quick-search, .home-heading [data-library-search]")
    .evaluateAll((nodes) => nodes.filter((node) => node.getClientRects().length).length);
  assert.equal(visible, 1, "大字号下必须始终有可用的首页搜索入口");
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator(".home-heading [data-library-search]").waitFor();
  assert(
    await page
      .locator(".home-search")
      .evaluate((slot) => slot.querySelector("form").clientWidth >= slot.clientWidth - 3),
    "桌面端搜索框应填满预留位置",
  );
  const brokenChunk = /\/DownloadsPage-[\w-]+\.js$/;
  await page.route(brokenChunk, (route) => route.abort());
  await page.evaluate(() => {
    location.hash = "/reader/downloads";
  });
  await page.getByRole("alert").filter({ hasText: "页面加载失败" }).waitFor();
  await nav.getByRole("link", { name: "首页" }).click();
  await button("继续收听").waitFor();
  await page.unroute(brokenChunk);
  console.log("✓ 平板大字号搜索可达，分块失败仍可用导航返回书库");

  const identityKey = "audiobook:active-identity";
  refreshFails = true;
  await page.reload();
  await button("重新连接").waitFor();
  assert.equal(await button("登录").count(), 0);
  assert.equal(await page.evaluate((key) => localStorage.getItem(key), identityKey), scope);
  refreshFails = false;
  await button("重新连接").click();
  await button("继续收听").waitFor();
  refreshFails = true;
  await page.reload();
  await button("重新连接").waitFor();
  refreshFails = false;
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await button("继续收听").waitFor();
  console.log("✓ 连接中断不误判为退出，手动重试与网络恢复都能回到书库");

  refreshHold = Promise.withResolvers();
  const stale = page.waitForResponse(/\/auth\/refresh$/);
  const started = page.waitForRequest(/\/auth\/refresh$/);
  const meBefore = count("/me");
  await page.locator(".account-trigger").click();
  await page.getByRole("menuitem", { name: "刷新会话" }).click();
  await started;
  await sibling.evaluate((key) => localStorage.removeItem(key), identityKey);
  await button("登录").waitFor();
  refreshHold.resolve();
  await (await stale).finished();
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
  );
  assert.equal(await page.evaluate((key) => localStorage.getItem(key), identityKey), null);
  assert.equal(count("/me"), meBefore);
  assert.equal(await page.title(), "沿江书库");
  await sibling.close();
  console.log("✓ 其他标签页退出后，迟到的刷新响应不会重新登录或保留书名");

  await page.reload();
  await button("继续收听").waitFor();
  await page.evaluate((scope) => {
    sessionStorage.setItem("audnext:search:" + scope + ":all", '["沿江"]');
    sessionStorage.setItem("audnext:download-requests:" + scope, "[]");
  }, scope);
  await page.locator(".account-trigger").click();
  await page.getByRole("menuitem", { name: "退出登录" }).click();
  await button("登录").waitFor();
  const stored = await page.evaluate(
    ({ branch, scope }) => [
      sessionStorage.getItem("audnext:search:" + scope + ":all"),
      sessionStorage.getItem("audnext:download-requests:" + scope),
      localStorage.getItem(branch + "damaged"),
    ],
    { branch, scope },
  );
  assert.deepEqual(stored, [null, null, "{"]);
  console.log("✓ 退出清除当前会话的搜索与下载记录，保留未确认的播放记录");
  await page.waitForFunction(() => !localStorage.getItem("audiobook:pending-logout"));
  await page.evaluate(
    ({ identityKey, scope }) => {
      localStorage.setItem(identityKey, scope);
      sessionStorage.setItem("audnext:search:" + scope + ":all", '["过期"]');
      sessionStorage.setItem("audnext:download-requests:" + scope, "[]");
      sessionStorage.setItem("audnext:search:other:device:all", '["保留"]');
    },
    { identityKey, scope },
  );
  await page.reload();
  await button("登录").waitFor();
  assert.deepEqual(
    await page.evaluate(
      (scope) => [
        sessionStorage.getItem("audnext:search:" + scope + ":all"),
        sessionStorage.getItem("audnext:download-requests:" + scope),
        sessionStorage.getItem("audnext:search:other:device:all"),
      ],
      scope,
    ),
    [null, null, '["保留"]'],
  );
  console.log("✓ 刷新发现会话失效，只清除过期身份在当前标签页的历史");
  signedIn = true;
  await testVisibleRefresh(browser, origin, branch + "pending", errors);
  // Use a clean context. A warm WebKit page can already have a usable copy
  // of the module despite a simulated outage on subsequent requests.
  const cold = await browser.newPage({ viewport: { width: 1440, height: 900 }, serviceWorkers: "block" });
  cold.on("pageerror", (e) => errors.push(e.message));
  await cold.route(/\/SearchExplorer-[\w-]+\.js$/, (route) => route.abort());
  await cold.goto(origin + "/app/#/reader");
  await cold.getByRole("button", { name: "继续收听" }).waitFor();
  await cold.getByRole("link", { name: "在书架搜索" }).click();
  await cold.locator(".catalog-page [data-library-search]").waitFor();
  console.log("✓ 首页搜索组件失败仍能续听，保留轻量书架搜索入口");
  await cold.evaluate(() => {
    const write = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      if (key === "audiobook:pending-logout") throw new DOMException("Full", "QuotaExceededError");
      write.call(this, key, value);
    };
  });
  await cold.locator(".account-trigger").click();
  await cold.getByRole("menuitem", { name: "退出登录" }).click();
  await cold.getByRole("button", { name: "登录", exact: true }).waitFor();
  assert.equal(count("/auth/logout"), 2);
  assert.equal(await cold.evaluate((key) => localStorage.getItem(key), identityKey), null);
  await cold.close();
  assert.deepEqual(errors, []);
  console.log("✓ 浏览器存储已满仍可在线退出，服务端确认后清除账号");
} finally {
  styles.resolve();
  resume.resolve();
  info.resolve();
  favorite.resolve();
  refreshHold?.resolve();
  catalogHold?.resolve();
  await browser.close();
  server.close();
}
