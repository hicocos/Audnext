import assert from "node:assert/strict";
import { waitForLayout } from "./browser.mjs";

// Isolated responses keep destructive controls away from any real account.
export async function testRecords({ page, go, button, check, id, book }) {
  const widths = [320, 390, 1024];
  const at = "2026-03-08T10:20:00.000Z";
  const dialog = (name) => page.getByRole("dialog", { name, exact: true });
  const action = (prefix) => page.getByRole("button", { name: new RegExp("^" + prefix) }).first();
  const confirm = async (name, command = "确认删除") => {
    const d = dialog(name);
    await d.getByRole("button", { name: command, exact: true }).click();
    await d.waitFor({ state: "detached" });
  };
  const pageOf = (items) => ({ items, next_cursor: null });
  const base = {
    note: "",
    membership_days: 30,
    group_id: id(700),
    group_name: "默认角色组",
    mine: true,
    pending: false,
    created_at: at,
    active: 0,
    used: 0,
    revoked: 0,
    joined: 0,
    quantity: 1,
    generated: 1,
  };
  const revoked = { ...base, batch_id: id(701), note: "旧批次", revoked: 1 };
  const used = { ...base, batch_id: id(702), note: "读者", used: 1, joined: 1 };
  const mixed = {
    ...base,
    batch_id: id(703),
    note: "保留可用码",
    quantity: 2,
    generated: 2,
    active: 1,
    used: 1,
    joined: 1,
  };
  const pending = {
    ...base,
    batch_id: id(704),
    note: "尚未完成",
    quantity: 2000,
    generated: 200,
    pending: true,
    used: 200,
    joined: 200,
  };
  const usable = { ...base, batch_id: id(707), note: "本批可用", active: 10, quantity: 10, generated: 10 };
  let batches = [revoked, used, mixed, pending, usable];
  let codes = [
    {
      invite_id: id(705),
      position: 1,
      status: "used",
      uses: 1,
      max_uses: 1,
      username: "newreader",
      redeemed_at: at,
      code: null,
    },
    {
      invite_id: id(706),
      position: 2,
      status: "active",
      uses: 0,
      max_uses: 1,
      username: null,
      code: "ABCD23456EFG",
    },
  ];
  const job = {
    library_id: id(3),
    type: "scan",
    submitted_at: at,
    progress: { processed: 1, total: 2, unit: "files" },
  };
  let jobs = [
    { ...job, job_id: id(710), state: "failed" },
    { ...job, job_id: id(711), state: "queued" },
  ];
  const event = { action: "signed_in", actor: id(1), occurred_at: at, details: {}, subject: id(1) };
  let events = [
    { ...event, event_id: 3001, routine: true },
    { ...event, event_id: 3000, routine: false, action: "invite_created" },
  ];
  const record = {
    feedback_id: id(720),
    status: "resolved",
    revision: 5,
    category: "general",
    source: "general",
    message: "感谢回复",
    reply: "已更新",
    created_at: at,
    updated_at: at,
  };
  let admin = [record],
    mine = [record],
    notices = [{ ...record, notification_id: id(721), read_at: null, feedback_revision: 5 }];
  const point = { book_ms: 6000, media_version_id: book.media_version_id, track_ms: 6000, track_id: id(730) };
  let recent = [{ item_id: book.item_id, title: book.title, revision: 7, position: point }];
  let completed = [
    {
      ...book,
      card: {
        completed: true,
        completion_revision: 8,
        has_audio: true,
        authors: ["作者"],
        narrators: [],
        favorite: false,
        progress_ms: 500,
      },
    },
  ];
  let history = [
    {
      event_id: id(731),
      interval_start: point,
      position: point,
      listened_ms: 6000,
      client_at: at,
      committed_at: at,
    },
  ];
  const path = "/admin/invites",
    calls = [];
  let hold = false,
    release,
    conflict = true;
  const pattern = "**/api/v1/**";
  async function handle(route) {
    const req = route.request(),
      url = new URL(req.url()),
      p = url.pathname.slice("/api/v1".length);
    const method = req.method(),
      q = url.searchParams;
    const respond = (json, status = 200) => route.fulfill({ status, json });
    const ok = () => route.fulfill({ status: 204 });
    if (method === "DELETE") calls.push(p + url.search);
    if (p === path) {
      if (hold)
        await new Promise((r) => {
          release = r;
        });
      const status = q.get("status");
      const total = (key) => batches.reduce((n, b) => n + Number(b[key]), 0);
      return respond({
        items: batches.filter((b) => !status || b[status] > 0),
        next_after: null,
        statistics: {
          joined: total("joined"),
          active: total("active"),
          revoked: total("revoked"),
          pending: total("pending"),
        },
      });
    }
    if (p === path + "/batches/" + revoked.batch_id) {
      batches = batches.filter((b) => b !== revoked);
      return ok();
    }
    if (p === path + "/batches/" + usable.batch_id) {
      assert.equal(q.get("revoke"), "true");
      batches = batches.filter((b) => b !== usable);
      return ok();
    }
    if (p === path + "/" + id(706)) {
      assert.equal(q.get("revoke"), "true");
      batches = batches.filter((b) => b !== mixed);
      codes = [];
      return ok();
    }
    if (p === path + "/batches/" + mixed.batch_id + "/codes")
      return respond({ items: codes, next_after: null });
    if (p === path + "/" + id(705)) {
      codes = codes.slice(1);
      mixed.used = mixed.joined = 0;
      return ok();
    }
    if (p === path + "/cleanup") {
      const body = req.postDataJSON();
      assert.equal(body.status, "used");
      if (body.snapshot) {
        if (conflict) {
          conflict = false;
          return respond({ code: "STATE_CONFLICT" }, 409);
        }
        assert.equal(body.snapshot, "checked");
        batches = batches.filter((b) => b !== used);
      }
      return respond({ count: 1, snapshot: conflict ? "initial" : "checked", more: false });
    }
    if (p === "/jobs" && method === "GET") return respond(pageOf(jobs));
    if (p === "/jobs/" + id(710) + "/history") {
      jobs = jobs.slice(1);
      return ok();
    }
    if (p === "/admin/events")
      return respond(
        events.filter((e) => q.get("scope") === "all" || e.routine === (q.get("scope") === "routine")),
      );
    if (p === "/admin/events/3001") {
      events = events.slice(1);
      return ok();
    }
    if (p === "/admin/feedback") return respond(admin);
    if (p === "/admin/feedback/" + record.feedback_id && method === "DELETE") {
      admin = [];
      return ok();
    }
    if (p === "/me/notifications") return respond(notices);
    if (p === "/me/notifications/summary") return respond({ unread: notices.length, items: notices });
    if (p === "/me/notifications/" + id(721)) {
      notices = [];
      return ok();
    }
    if (p === "/me/feedback") return respond(mine);
    if (p === "/me/feedback/" + record.feedback_id && method === "DELETE") {
      mine = [];
      return ok();
    }
    if (p === "/me/continue") return respond(pageOf(recent));
    if (p === "/items" && q.get("listening") === "completed_history") return respond(pageOf(completed));
    if (p === "/me/recent/" + book.item_id) {
      if (q.get("shelf") === "completed") {
        assert.equal(q.get("revision"), "8");
        completed = [];
      } else {
        assert.equal(q.get("revision"), "7");
        recent = [];
      }
      return ok();
    }
    if (p === "/items/" + book.item_id + "/history") return respond(pageOf(history));
    if (p === "/items/" + book.item_id + "/history/" + id(731)) {
      history = [];
      return ok();
    }
    await route.fallback();
  }
  await page.route(pattern, handle);
  try {
    await go("admin/invites");
    await page.locator(".invite-entry").first().waitFor();
    assert.equal(await page.locator(".invite-row .remove-records").count(), 5);
    for (const width of [390, 1440]) {
      await page.setViewportSize({ width, height: 844 });
      await waitForLayout(page);
      const positions = () =>
        page.evaluate(() =>
          Array.from(document.querySelectorAll(".invite-tools form,.invite-stats button"), (el) => {
            const { x, y, width, height } = el.getBoundingClientRect();
            return [x, y, width, height, el.textContent];
          }),
        );
      const base = await positions();
      hold = true;
      const stats = page.locator(".invite-stats");
      await stats.locator("button").nth(2).click();
      await page.locator(".invite-results [inert]").waitFor({ state: "attached" });
      assert.deepEqual(await positions(), base);
      for (let i = 0; !release && i < 250; i++) await page.waitForTimeout(10);
      assert.ok(release, "等待筛选请求");
      hold = false;
      release();
      release = null;
      await page.locator(".invite-results[aria-busy=false]").waitFor();
      assert.deepEqual(await positions(), base);
      await button("清除筛选").click();
      await page.locator(".invite-row").nth(3).waitFor();
    }
    await check("邀请记录和筛选位置稳定", widths);
    const trash = action("删除邀请记录 旧批次");
    await trash.click();
    await confirm("删除邀请记录", "取消");
    assert.equal(calls.length, 0);
    await trash.click();
    await check("删除邀请记录的确认范围", widths);
    await confirm("删除邀请记录");
    await trash.waitFor({ state: "detached" });
    await page.locator(".invite-entry").filter({ hasText: "保留可用码" }).click();
    await button("删除第 1 个邀请码记录").click();
    await confirm("删除邀请记录");
    await page.locator(".invite-code-list [data-state=used]").waitFor({ state: "detached" });
    assert.equal(await page.locator(".invite-code-list [data-state=active]").count(), 1);
    await dialog("保留可用码").getByRole("button", { name: "关闭弹窗" }).click();
    await page.locator(".invite-stats button").nth(1).click();
    await button("清理邀请记录").click();
    const sheet = dialog("清理邀请记录");
    await sheet.getByRole("button", { name: "确认清理" }).click();
    await sheet.getByText(/记录已变化/).waitFor();
    await sheet.getByRole("button", { name: "重新核对" }).click();
    await confirm("清理邀请记录", "确认清理");
    await page.locator(".invite-entry").filter({ hasText: "读者" }).waitFor({ state: "detached" });
    assert.deepEqual(calls, [path + "/batches/" + revoked.batch_id, path + "/" + id(705)]);
    await button("清除筛选").click();
    await action("删除邀请记录 尚未完成").click();
    await dialog("删除整批邀请记录")
      .getByText(/生成任务也会停止/)
      .waitFor();
    await confirm("删除整批邀请记录", "取消");
    await page.setViewportSize({ width: 390, height: 844 });
    await action("删除邀请记录 本批可用").click();
    await dialog("删除整批邀请记录")
      .getByText(/10 个可用码和对应链接会立即失效/)
      .waitFor();
    await confirm("删除整批邀请记录");
    await action("删除邀请记录 本批可用").waitFor({ state: "detached" });
    await page.locator(".invite-entry").filter({ hasText: "保留可用码" }).click();
    await button("删除第 2 个邀请码记录").click();
    await dialog("删除邀请记录")
      .getByText(/该邀请码和链接会立即失效/)
      .waitFor();
    await confirm("删除邀请记录");
    await dialog("保留可用码").waitFor({ state: "detached" });
    assert.deepEqual(calls.slice(2), [
      path + "/batches/" + usable.batch_id + "?revoke=true",
      path + "/" + id(706) + "?revoke=true",
    ]);
    // Finish the deletion flow before measuring the next page's tap targets.
    await page.locator(".toast-note").first().waitFor({ state: "detached" });
    await page.getByRole("link", { name: "入库", exact: true }).click();
    await action("删除任务记录").waitFor();
    assert.equal(await page.locator(".job-entry").count(), 2);
    assert.equal(await page.locator(".record-line .remove-records").count(), 1);
    await check("仅结束的任务可删除记录", widths);
    await action("删除任务记录").click();
    await confirm("删除任务记录");
    await action("删除任务记录").waitFor({ state: "detached" });
    await go("admin/audit");
    await page.locator(".audit-entry").first().waitFor();
    assert.equal(await page.locator(".record-line .remove-records").count(), 0);
    await page.locator(".audit-tabs button").filter({ hasText: "日常" }).click();
    await action("删除日常日志").click();
    await confirm("删除日常日志");
    await action("删除日常日志").waitFor({ state: "detached" });
    await go("admin/feedback");
    await action("删除反馈记录").click();
    await confirm("删除已解决的反馈");
    assert.ok(calls.includes("/admin/feedback/" + record.feedback_id + "?revision=5"));
    await go("reader/personal?tab=feedback");
    await action("删除消息 ").waitFor();
    await check("站内消息和个人反馈分开移除", widths);
    await action("删除消息 ").click();
    await confirm("删除站内消息");
    await action("删除消息 ").waitFor({ state: "detached" });
    await action("删除我的反馈 ").click();
    await confirm("删除反馈记录");
    await action("删除我的反馈 ").waitFor({ state: "detached" });
    await go("reader/collections?tab=recent");
    await action("移除《.*》的在听记录").waitFor();
    await check("在听记录移除和播放分开", widths);
    await action("移除《.*》的在听记录").click();
    await confirm("移除在听记录");
    await page.getByText("还没有可续听的书").waitFor();
    await page.getByRole("link", { name: "已听完", exact: true }).click();
    await action("移除《.*》的已听完记录").waitFor();
    await check("已听完列表保留标记", widths);
    await page.setViewportSize({ width: 320, height: 568 });
    const heading = page.locator(".recent-entries .book-caption h3").first();
    assert(
      await heading.evaluate((el) => el.clientWidth >= 3 * parseFloat(getComputedStyle(el).fontSize)),
      "大字号下已听完记录的书名应至少能显示三个字",
    );
    await action("移除《.*》的已听完记录").click();
    await confirm("移除已听完记录");
    await page.getByText("暂无已听完记录").waitFor();
    await go("reader/book/" + book.item_id);
    await button("收听历史").click();
    await action("删除收听记录 ").waitFor();
    await check("书籍收听明细与单条删除", widths);
    await action("删除收听记录 ").click();
    await confirm("删除收听记录");
    await page.getByText("暂无收听历史").waitFor();
    assert.equal(calls.length, 12);
  } finally {
    if (release) release();
    await page.unroute(pattern, handle);
  }
}
