import assert from "node:assert/strict";
import { createHash } from "node:crypto";

// The packaged client talks to the same paths it uses on the real server.
// Keep the private feedback content out of the badge response.
export function interactionTests(id, book) {
  const notices = [2, 1].map((n) => ({
    notification_id: id(2400 + n),
    feedback_id: id(2600 + n),
    feedback_revision: 2,
    created_at: "2026-02-0" + n + "T08:00:00Z",
    read_at: null,
    status: "resolved",
    category: "metadata",
  }));
  const audio = Buffer.from([73, 68, 51, 2, 0, 0, 0, 0, 0, 0]);
  const track = {
    url: "/api/v1/media/" + book.media_version_id + "/downloads/" + id(10),
    content_type: "audio/mpeg",
    length_bytes: audio.length,
    sha256: createHash("sha256").update(audio).digest("hex"),
  };
  const manifest = "/items/" + book.item_id + "/media-versions/" + book.media_version_id + "/download";
  const reads = [];
  let transfers = 0;
  let wallPages = 0;
  let pendingWall;
  let failAuthorLookup = false;
  async function respond(route, url, path) {
    const reply = (json) => route.fulfill({ json });
    if (
      path === "/discovery/entities" &&
      url.searchParams.get("kind") === "authors" &&
      url.searchParams.get("q") === "远方" &&
      failAuthorLookup
    ) {
      failAuthorLookup = false;
      return route.fulfill({ status: 503, json: { code: "SERVICE_UNAVAILABLE" } });
    }
    if (path === "/me/notifications/summary") {
      return reply({ unread: notices.filter((item) => !item.read_at).length, items: notices });
    }
    for (const item of notices) {
      if (path === "/me/feedback/" + item.feedback_id) {
        return reply({
          ...item,
          revision: 2,
          updated_at: item.created_at,
          source: "personal",
          message: "第二章缺少标题",
          reply: "已补齐章节名。",
        });
      }
      const prefix = "/me/notifications/" + item.notification_id + "/";
      if (!path.startsWith(prefix)) continue;
      assert.equal(route.request().method(), "PUT");
      reads.push(path);
      if (path.endsWith("read-through")) {
        const batch = notices.filter((row) => row.created_at <= item.created_at && !row.read_at);
        for (const row of batch) row.read_at = new Date().toISOString();
        return reply({ updated: batch.length });
      }
      assert.equal(path, prefix + "read");
      item.read_at = new Date().toISOString();
      return route.fulfill({ status: 204 });
    }
    if (path === manifest) {
      return reply({ item_id: book.item_id, media_version_id: book.media_version_id, files: [track] });
    }
    if (url.pathname === track.url) {
      transfers++;
      assert.equal(route.request().method(), "GET");
      return route.fulfill({
        headers: { "Content-Type": track.content_type, "Content-Disposition": "attachment" },
        body: audio,
      });
    }
    if (path === "/me/shelf/" + id(2871)) {
      assert.equal(route.request().method(), "PUT");
      return route.fulfill({ status: 204 });
    }
    if (path === "/items" && url.searchParams.get("q") === "封面墙") {
      const cursor = url.searchParams.get("cursor");
      assert(!cursor || cursor === "wall+/=");
      if (cursor) assert(!url.searchParams.has("include_total"));
      const first = cursor ? 35 : 0;
      const items = Array.from({ length: cursor ? 37 : 36 }, (_, i) => ({
        ...book,
        title: "藏书 " + (first + i + 1),
        item_id: id(2800 + first + i),
        card: {
          authors: first + i ? ["作者"] : [],
          narrators: ["云杉"],
          has_audio: true,
          favorite: false,
        },
      }));
      wallPages++;
      // The next page can take longer than the old 2.5s restoration deadline.
      if (cursor && wallPages === 4) await new Promise((resolve) => setTimeout(resolve, 2800));
      if (cursor && pendingWall) await pendingWall.promise;
      return reply({ items, next_cursor: cursor ? null : "wall+/=" });
    }
    return false;
  }

  async function menuAndBell({ page, check, button, text }) {
    const bell = button("站内消息，2 条未读");
    const account = page.locator(".account-trigger");
    await account.focus();
    await page.keyboard.press("Enter");
    await page.getByRole("menu", { name: "账户菜单" }).waitFor();
    await page.keyboard.press("ArrowDown");
    await page.waitForFunction(() => document.activeElement?.getAttribute("role") === "menuitem");
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => document.activeElement?.classList.contains("account-trigger"));
    await bell.click();
    await page.locator(".notice-list button").first().waitFor();
    assert.equal(reads.length, 0);
    await check("消息铃预览不泄露原文或提前标为已读", [320, 1440]);
    assert.equal(await page.getByText("第二章缺少标题").count(), 0);
    await page.locator(".notice-list button").first().click();
    await text("已补齐章节名。");
    await button("关闭弹窗").click();
    await button("站内消息，1 条未读").click();
    await button("全部标为已读").click();
    await button("站内消息").waitFor();
    await text("暂无未读");
    assert.deepEqual(reads, [
      "/me/notifications/" + id(2402) + "/read",
      "/me/notifications/" + id(2401) + "/read-through",
    ]);
    await button("关闭消息").click();
    const receipt = page.locator('.toast-note[data-type="success"]');
    await receipt.getByText(/条消息标为已读/).waitFor();
    assert.equal(await receipt.getByRole("button").count(), 0);
    const refresh = button("刷新书库");
    await refresh.click();
    await page.locator('.refresh-action[data-action="success"]').waitFor();
    await receipt.waitFor({ state: "detached", timeout: 3500 });
    console.log("✓ 账户菜单方向键和焦点恢复、消息已读联动、主动刷新回执");
  }

  async function explore({ page, go, button, text, check }) {
    await go("reader/search");
    const bookQueries = [];
    const record = (request) => {
      const { pathname, searchParams } = new URL(request.url());
      if (pathname === "/api/v1/items") bookQueries.push(searchParams.get("q"));
    };
    page.on("request", record);
    const input = page.locator(".search-explorer [data-library-search]");
    await input.focus();
    const drops = page.locator(".search-drops");
    await drops.getByRole("button", { name: "作者" }).waitFor();
    assert.deepEqual(
      await drops
        .locator("button")
        .evaluateAll((buttons) => buttons.map((b) => b.getAttribute("aria-label"))),
      ["书目", "作者", "演播者", "系列"],
    );
    await drops.getByRole("button", { name: "作者" }).click();
    assert.equal(await drops.locator('[aria-label="作者"]').getAttribute("aria-pressed"), "true");
    failAuthorLookup = true;
    await input.fill("远方");
    await page.locator(".search-drops[inert]").waitFor({ state: "attached" });
    await page.locator('.search-scopes [aria-label="作者"][aria-pressed="true"]').waitFor();

    await page.locator(".lookup-status").getByRole("button", { name: "重试" }).click();
    await page.getByRole("option", { name: /远方作家/ }).waitFor();
    assert(!bookQueries.includes("远方"), "仅查找作者时不应同时请求书目");
    page.off("request", record);
    await input.focus();
    await page.keyboard.press("ArrowDown");
    await page.locator(".lookup-row[data-highlighted]").waitFor();
    await page.keyboard.press("Enter");
    await text("作者 · 远方作家");
    await go("reader/search");
    await button("远方").waitFor();
    await button("清空最近搜索").click();
    await input.fill("封面墙");
    await input.press("Enter");
    await page.locator(".book-card").first().waitFor();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole("button", { name: /切换布局/ }).click();
    await page.getByRole("menuitemradio", { name: "封面墙" }).click();
    await page.locator(".wall-tile").first().waitFor();
    await page.locator('[aria-posinset="1"] .wall-caption').getByText("演播 · 云杉").waitFor();
    await page.locator('[aria-posinset="2"] .wall-caption').getByText("作者", { exact: true }).waitFor();
    await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
    await text("共 72 本");
    await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
    await page.locator('[aria-posinset="72"]').waitFor();
    assert((await page.locator(".wall-tile").count()) < 72);
    assert.equal(wallPages, 2);
    const original = await page.evaluate(() => window.scrollY);
    await go("reader/collections");
    await page.getByRole("heading", { name: "已收藏的书" }).waitFor({ state: "attached" });
    await page.goBack();
    await text("共 72 本");
    await page.waitForFunction((y) => Math.abs(window.scrollY - y) < 2, original);
    assert.equal(wallPages, 4, "返回时应按当前权限重新读取两页");
    pendingWall = Promise.withResolvers();
    try {
      const request = page.waitForRequest(
        (req) => new URL(req.url()).searchParams.get("cursor") === "wall+/=",
      );
      await page.evaluate(
        (item) => window.dispatchEvent(new CustomEvent("audnext:progress-saved", { detail: item })),
        id(2871),
      );
      await request;
      await button("收藏《藏书 72》").click();
      await button("取消收藏《藏书 72》").waitFor();
    } finally {
      pendingWall.resolve();
    }
    await page.locator('.wall-items[aria-busy="false"]').waitFor();
    assert.equal(wallPages, 5, "进度变更只刷新所在的封面墙分页");
    assert.equal(await button("取消收藏《藏书 72》").count(), 1);
    await button("回到顶部").click();
    await page.locator('[aria-posinset="1"]').waitFor();
    // At a fixed viewport, the 150% font setting changes the column count.
    // Growing the list must not in turn trigger another measurement loop.
    await page.setViewportSize({ width: 320, height: 568 });
    const previousSize = await page.evaluate(() => {
      const style = document.documentElement.style;
      const previous = style.fontSize;
      style.fontSize = "150%";
      return previous;
    });
    const fitColumns = (count) =>
      page.waitForFunction((columns) => {
        const row = document.querySelector(".wall-items");
        const first = row?.querySelector('[aria-posinset="1"]');
        const second = row?.querySelector('[aria-posinset="2"]');
        if (!first || !second) return false;
        const last = columns === 1 ? first : second;
        return (
          (first.offsetTop === second.offsetTop) === (columns === 2) &&
          Math.abs(last.getBoundingClientRect().right - row.getBoundingClientRect().right) <= 1
        );
      }, count);
    await fitColumns(1);
    await page.evaluate((size) => (document.documentElement.style.fontSize = size), previousSize);
    await fitColumns(2);
    await check("封面墙续页、去重与窗口渲染", [320, 768, 1440]);
    await button("封面视图").click();
    await page.locator(".book-card").first().waitFor();
  }

  async function downloads({ page, button }) {
    await button("下载音轨").click();
    // The verified label is transient. Observe it while the browser accepts
    // the file, before waiting for the OS to finish saving the download.
    const [result] = await Promise.all([
      page.waitForEvent("download"),
      page
        .locator('.download-action[data-verified][data-phase="success"]')
        .getByText("已校验", { exact: true })
        .waitFor(),
      page
        .getByRole("dialog", { name: "下载音轨" })
        .getByRole("button", { name: "下载", exact: true })
        .click(),
    ]);
    assert.equal(await result.failure(), null);
    assert.match(result.suggestedFilename(), /第01轨\.mp3$/);
    assert.equal(transfers, 1);
    await button("关闭弹窗").click();
    console.log("✓ 单次音轨传输、校验和中文文件名");
  }
  return { respond, menuAndBell, explore, downloads };
}
