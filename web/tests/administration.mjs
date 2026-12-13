import assert from "node:assert/strict";
import { testCleanupSlide } from "./slide.mjs";
import { siteOperations } from "./site-operations.mjs";

/** Synthetic data only. Test through the same browser and strict CSP as the reader. */
export function administration({ id, identity, empty }) {
  const at = "2026-01-03T02:05:06Z";
  const site = siteOperations(id, at);
  const libraries = ["文学书房", "纪实", "旅行", "小剧场"].map((name, i) => ({
    library_id: id(i + 3),
    name,
    availability: "online",
    manage: true,
    edit: true,
    publish: true,
    review_new_items: false,
    metadata_precedence: ["folderStructure", "audioMetatags", "nfoFile", "txtFiles", "opfFile", "absMetadata"],
    root_count: i === 1 ? 0 : 1,
    item_count: i === 2 ? 2 : 0,
  }));
  const group = {
    group_id: id(53),
    name: "共读组",
    description: "家庭共享",
    member_count: 2,
    pending_invites: 0,
    revision: 1,
    updated_at: at,
    grants: [
      {
        library_id: id(3),
        library_name: "文学书房",
        read: true,
        play: true,
        download: false,
        manage: false,
        publish: false,
        edit: false,
      },
    ],
  };
  const defaults = {
    ...group,
    group_id: id(54),
    name: "默认角色组",
    is_default: true,
    registration_default: true,
    grants: [],
    limits: {
      revision: 1,
      device_limit: 20,
      playback_limit: 8,
      download_limit: 3,
      download_seconds: 300,
      scan_queue: 64,
      transcode_queue: 32,
      sync_batch: 100,
      admin_batch: 20,
    },
  };
  group.limits = { ...defaults.limits, device_limit: 4 };
  const roles = [defaults, group];
  const rules = {
    name: "测试书库",
    registration: "invite",
    maintenance: false,
    default_group_id: defaults.group_id,
    scanner_parse_subtitle: false,
    version: 1,
    help: "",
    contact: "",
    announcement: "",
  };
  const codes = ["ABCD23456EFG", "HJKL78923MNP", "QRST23456UVW"].map((code, i) => ({
    code,
    invite_id: id(71 + i),
    position: i + 1,
    status: "active",
  }));
  const batch = {
    batch_id: id(60),
    note: "",
    pending: false,
    mine: true,
    quantity: codes.length,
    generated: codes.length,
    group_id: group.group_id,
    group_name: group.name,
    membership_days: 30,
    used: 0,
    joined: 0,
    revoked: 0,
    active: codes.length,
    created_at: at,
  };
  const batchPath = "/admin/invites/batches/" + batch.batch_id;
  let issued = false;
  const items = ["没有录音的书", "行记".repeat(90)].map((title, i) => ({
    title,
    library_id: id(5),
    item_id: id(90 + i),
    status: "published",
    has_audio: i > 0,
    media_version_id: id(95 + i),
    cover_url: null,
    fields: { title, authors: ["旅行者"] },
    base_fields: { title, authors: ["旅行者"] },
    base_sources: {},
    overrides: {},
    source_reachability: "online",
    scan_coverage: "complete",
    media_verified: true,
    health: "available",
    can_edit: true,
    missing_fields: [],
  }));
  const unchanged = {
    job_id: id(68),
    library_id: id(3),
    type: "scan",
    state: "succeeded",
    submitted_at: at,
    automatic: true,
    unchanged: true,
    progress: { processed: 0, total: 0, unit: "files" },
  };
  const devices = [
    { device_id: identity.device.device_id, name: "手机", created_at: at, revoked_at: null },
    { device_id: id(41), name: "旧平板", created_at: at, revoked_at: at },
  ];
  const events = [5, 3].map((event_id) => ({
    event_id,
    action: "signed_in",
    occurred_at: at,
    details: { transport: "web" },
  }));
  const history = [];
  async function respond(route, url, path) {
    const req = route.request(),
      method = req.method();
    const query = url.searchParams;
    const body = req.postData() ? req.postDataJSON() : undefined;
    history.push({ method, path, body, query });
    const reply = async (json, status = 200) => {
      await route.fulfill(status === 204 ? { status } : { json, status });
      return true;
    };
    switch (path) {
      case "/admin/libraries":
        return reply({ ...empty, items: libraries });
      case "/admin/groups":
        return reply(roles);
      case "/admin/groups/" + group.group_id + "/limits":
        assert.equal(method, "PUT");
        assert.equal(body.revision, group.limits.revision);
        group.limits = { ...body, revision: body.revision + 1 };
        return reply(group.limits);
      case "/admin/rules":
        if (method === "PUT") Object.assign(rules, body, { version: rules.version + 1 });
        return reply(rules);
      case "/admin/users":
        return reply(
          query.has("status")
            ? []
            : [
                {
                  username: "reader",
                  user_id: id(77),
                  administrator: false,
                  groups: [],
                  grants: [],
                  devices: 2,
                  active_playback: 0,
                  active_downloads: 0,
                },
              ],
        );
      case "/admin/invites":
        if (method === "POST") {
          issued = true;
          return reply(
            { batch_id: batch.batch_id, generated: batch.generated, quantity: batch.quantity },
            201,
          );
        }
        return reply({
          items: issued ? [batch] : [],
          next_after: null,
          statistics: { active: issued ? batch.active : 0, joined: 0, revoked: batch.revoked, pending: 0 },
        });
      case batchPath + "/codes":
        assert.equal(method, "POST");
        return reply({
          items: codes.filter(
            (c) =>
              (!query.has("status") || c.status === query.get("status")) &&
              c.position > Number(query.get("after")),
          ),
          next_after: null,
        });
      case "/admin/invites/" + codes[0].invite_id + "/revoke":
        codes[0].status = "revoked";
        codes[0].code = null;
        batch.active--;
        batch.revoked++;
        return reply(null, 204);
      case batchPath + "/revoke": {
        const revoked = batch.active;
        batch.revoked += revoked;
        batch.active = 0;
        for (const code of codes) {
          code.status = "revoked";
          code.code = null;
        }
        return reply({ revoked });
      }
      case "/operations/items":
        return reply(
          query.get("library_id") === id(5)
            ? items.filter(
                (it) =>
                  (query.get("quality") !== "unrecorded" || !it.has_audio) &&
                  (it.title.includes(query.get("q") || "") || it.item_id === query.get("q")),
              )
            : [],
        );
      case "/operations/items/" + id(90):
        return reply({ ...items[0], revision: 1, can_edit: false });
      case "/operations/libraries":
        return reply(libraries);
      case "/operations/libraries/" + id(3) + "/review": {
        assert.equal(method, "PUT");
        assert.deepEqual([...body.metadata_precedence].sort(), [...libraries[0].metadata_precedence].sort());
        Object.assign(libraries[0], body);
        return reply({library_id: id(3), ...body});
      }
      case "/operations/libraries/" + id(3) + "/roots":
      case "/operations/libraries/" + id(4) + "/roots": {
        const library_id = path.split("/")[3];
        return reply({
          library_id,
          can_bind: true,
          active_job: null,
          items:
            library_id === id(4)
              ? []
              : [
                  {
                    root_id: id(62),
                    path: "/audiobooks/books/" + "长目录".repeat(12),
                    coverage: "complete",
                    availability: "online",
                    configured_at: at,
                    reconciled_at: at,
                    item_count: 0,
                  },
                ],
        });
      }
      case "/jobs":
        return reply(query.get("hide_unchanged") === "true" ? empty : { ...empty, items: [unchanged] });
      case "/jobs/" + id(68):
        return reply({
          ...unchanged,
          root_id: id(62),
          generation: 1,
          attempt_count: 1,
          max_attempts: 3,
          scan_counts: { enumerated: 2, cache_hits: 1, probe_calls: 1, catalog_writes: 0 },
        });
      case "/jobs/" + id(68) + "/attempts":
        return reply({
          ...empty,
          items: [
            {
              generation: 1,
              started_at: at,
              ended_at: at,
              outcome: "succeeded",
              error_code: null,
              processes_reaped: true,
            },
          ],
        });
      case "/jobs/" + id(68) + "/diagnostics":
        return reply([
          {
            root_id: id(62),
            coverage: "complete",
            walked_entries: 2,
            inventory_slices: 1,
            reused_entries: 1,
            enumeration_buffer_peak: 2,
            more_roots: false,
            files: [{ path: "故事/第一章.mp3", state: "invalid", code: "PROBE_REJECTED" }],
          },
        ]);
      case "/admin/events/policy":
        return reply({ routine_days: 30, important_days: 180, important: 0, routine: 2, revision: 1 });
      case "/admin/events":
        return reply(query.get("scope") === "important" ? [] : events);
      case "/admin/events/cleanup":
        return reply({ through: 5, count: 2, confirmed: body.confirm === true });
      case "/me/membership-points":
        return reply({ membership_status: "permanent", balance: 0, items: [] });
      case "/devices":
        return reply({
          ...empty,
          items: devices.filter((d) => !!d.revoked_at === (query.get("state") === "revoked")),
        });
      case "/devices/" + id(41):
        devices.pop();
        return reply(null, 204);
      case "/me/security-events":
        if (method === "DELETE") {
          events.length = 0;
          return reply(null, 204);
        }
        return reply(events);
      default:
        return site.respond(path, query, method, body, reply);
    }
  }
  async function test({ page, button, go, check, text }) {
    const dialog = (name) => page.getByRole("dialog", { name, exact: true });
    const entries = (path) => history.filter((h) => h.path === path);
    const last = (path) => entries(path).at(-1);
    const click = (name) => button(name).click();
    const widths = [320, 390, 1024];
    const rail = page.locator(".admin-stage");
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.locator(".admin-stage[data-pinned]").waitFor();
    const tail = await rail.locator("main").evaluate((main) => {
      const bottom = main.getBoundingClientRect().bottom + scrollY;
      return document.documentElement.scrollHeight - Math.max(bottom, innerHeight);
    });
    assert.ok(tail < 2, "桌面端不应为隐藏的底栏留出滚动区域");
    await page.setViewportSize({ width: 1080, height: 820 });
    await click("固定展开侧边栏");
    await page.locator(".admin-stage[data-pinned]").waitFor();
    await page.reload();
    await text("运行状态");
    assert.equal(await rail.getAttribute("data-pinned"), "true");
    await click("收起侧边栏");
    assert.equal(await rail.getAttribute("data-pinned"), null);
    await page.setViewportSize({ width: 390, height: 844 });
    const more = page.getByRole("navigation", { name: "管理快捷导航" }).getByRole("button", { name: "全部" });
    const opener = button("打开管理导航");
    const drawer = dialog("管理导航");
    await more.tap();
    await drawer.waitFor();
    assert.equal(await drawer.getAttribute("data-swipe-direction"), "left");
    const box = await drawer.boundingBox();
    assert(box && box.x === 0 && box.y === 0 && box.height === 844 && box.width <= 264);
    const links = drawer.getByRole("link");
    assert.equal(await links.count(), 13);
    await drawer.getByRole("link", { name: "人机验证" }).waitFor();
    const first = await links.nth(0).boundingBox();
    const second = await links.nth(1).boundingBox();
    assert(first && second && first.x === second.x && second.y >= first.y + first.height - 1);
    await page.setViewportSize({ width: 320, height: 568 });
    assert((await drawer.boundingBox()).width <= 256, "小屏右侧至少留出 64px 关闭区域");
    const wrapped = await links
      .locator("span")
      .evaluateAll((labels) =>
        labels
          .filter((label) => label.offsetHeight > parseFloat(getComputedStyle(label).lineHeight) + 1)
          .map((label) => label.textContent),
      );
    assert.deepEqual(wrapped, [], "大字号下的菜单文字应保持单行");
    await check("左侧管理导航", [320, 390, 768]);
    await page.keyboard.press("Escape");
    await drawer.waitFor({ state: "detached" });
    await opener.focus();
    await page.keyboard.press("Enter");
    await drawer.waitFor();
    await page.keyboard.press("Escape");
    await drawer.waitFor({ state: "detached" });
    await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "打开管理导航");
    await page.setViewportSize({ width: 390, height: 844 });
    await opener.tap();
    await drawer.waitFor();
    await page.touchscreen.tap(378, 260);
    await drawer.waitFor({ state: "detached" });
    await more.tap();
    await drawer.getByRole("link", { name: "角色组" }).tap();
    await drawer.waitFor({ state: "detached" });
    console.log("✓ 侧栏固定、刷新后恢复、手机菜单双入口、遮罩与焦点恢复");
    await text(group.name);
    await click("新建角色组");
    await page.getByLabel("组名", { exact: true }).fill("资料室");
    await click("批量设置");
    await click("全选书库");
    await click("可下载");
    await check("大字号下的多书库权限草稿", widths);
    await click("应用到 4 座书库");
    await dialog("批量设置书库权限").waitFor({ state: "detached" });
    assert.equal(await page.locator(".group-grant").count(), 4);
    await click("取消");
    await click("放弃修改");
    assert(entries("/admin/groups").every((call) => call.method === "GET"));
    assert.equal(await button("删除角色组" + defaults.name).count(), 0);
    await page
      .locator(".group-card")
      .filter({ hasText: group.name })
      .getByRole("link", { name: "邀请入组" })
      .click();
    const editor = dialog("生成邀请码");
    const selector = editor.getByLabel("授权角色组");
    await selector.locator("option").filter({ hasText: group.name }).waitFor({ state: "attached" });
    assert.equal(await selector.inputValue(), group.group_id);
    assert.deepEqual(
      await selector.evaluate((select) => Array.from(select.options, (option) => option.text)),
      [defaults.name, group.name],
    );
    await editor.getByLabel("生成数量").fill("3");
    await editor.getByLabel("账号服务天数").fill("30");
    await check("按组生成邀请、不列书库或空授权", widths);
    await click("生成");
    const detail = dialog("邀请码");
    const ticket = detail.locator(".ticket-code");
    await ticket.first().waitFor();
    assert.equal((await ticket.first().innerText()).trim(), "ABCD-2345-6EFG");
    assert.deepEqual(entries("/admin/invites").find((call) => call.method === "POST").body, {
      group_id: group.group_id,
      group_revision: group.revision,
      quantity: 3,
      membership_days: 30,
      note: "",
    });
    await check("批量邀请码与复制操作", widths);
    await page.evaluate(() => {
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: {
          writeText: async (value) => {
            if (window.denyClipboard) throw new DOMException("Denied", "NotAllowedError");
            window.copiedForTest = value;
          },
        },
      });
    });
    const copy = async (label, expected) => {
      await page.evaluate(() => {
        window.copiedForTest = null;
      });
      await detail.getByRole("button", { name: label, exact: true }).click();
      await page.waitForFunction(() => window.copiedForTest);
      assert.equal(await page.evaluate(() => window.copiedForTest), expected);
    };
    const prefix = new URL(page.url()).origin + "/app/#invite=";
    await copy("复制全部邀请码", codes.map((c) => c.code).join("\n"));
    await copy("复制全部链接", codes.map((c) => prefix + c.code).join("\n"));
    await detail.getByLabel("选择第 2 个邀请码").check();
    await copy("复制选中邀请码", codes[1].code);
    await copy("复制选中链接", prefix + codes[1].code);
    await click("取消选择");
    await copy("复制第 3 个邀请码", codes[2].code);
    await page.evaluate(() => {
      window.denyClipboard = true;
    });
    await detail.getByRole("button", { name: "复制全部链接" }).click();
    const manual = dialog("手动复制");
    assert.equal(await manual.locator("textarea").inputValue(), codes.map((c) => prefix + c.code).join("\n"));
    assert(!(await page.locator(".toast-stack").first().innerText()).includes("ABCD"));
    await manual.getByRole("button", { name: "关闭弹窗" }).click();
    await page.evaluate(() => {
      delete navigator.clipboard;
      delete window.copiedForTest;
      delete window.denyClipboard;
    });
    await click("撤销第 1 个邀请码");
    await click("确认撤销");
    await detail.locator(".invite-code-list [data-state=revoked]").waitFor();
    await click("撤销本批可用码");
    await click("确认撤销");
    await page.locator(".invite-entry").getByText("已撤销", { exact: true }).waitFor();
    assert.equal(last(batchPath + "/revoke").method, "POST");
    const revoked = page.locator(".invite-stats").getByRole("button", { name: /已撤销/ });
    const filteredInvites = page.waitForResponse((response) =>
      response.url().includes("invites?status=revoked"),
    );
    await revoked.click();
    await filteredInvites;
    assert.equal(await revoked.getAttribute("aria-pressed"), "true");
    await check("邀请统计与批次筛选", widths);
    await click("清除筛选");
    assert.equal(await revoked.getAttribute("aria-pressed"), "false");
    await click("生成邀请码");
    await selector.locator("option").filter({ hasText: defaults.name }).waitFor({ state: "attached" });
    assert.equal(await selector.inputValue(), defaults.group_id);
    await click("取消");

    await go("admin/settings?tab=access");
    const defaultRole = page.getByRole("combobox", { name: "默认授权角色组" });
    await defaultRole.locator("option").filter({ hasText: group.name }).waitFor({ state: "attached" });
    assert.equal(await defaultRole.inputValue(), defaults.group_id);
    assert.doesNotMatch(await page.locator("main").innerText(), /默认授权书库|由管理员后续分配|版本 [0-9]/);
    await check("角色组注册设置与单行页头", widths);
    await click("扫描设置");
    const subtitles = page.getByRole("switch", { name: "从书名目录拆分副标题" });
    await subtitles.waitFor();
    assert.equal(await subtitles.getAttribute("aria-checked"), "false");
    await text("书名「三体 - 地球往事」，演播者「张三」。");
    await subtitles.click();
    await text("书名「三体」，副标题「地球往事」，演播者「张三」。");
    await check("全站扫描设置与副标题预览", widths);
    await click("保存站点规则");
    await page.locator(".rule-submit").waitFor({ state: "detached" });
    assert.equal(last("/admin/rules").body.scanner_parse_subtitle, true);
    await page.reload();
    await subtitles.waitFor();
    assert.equal(await subtitles.getAttribute("aria-checked"), "true");
    await click("使用限额");
    const picker = page.getByRole("combobox", { name: "角色组", exact: true });
    const devices = page.getByRole("spinbutton", { name: /每人设备上限/ });
    async function selectGroup(id, expectedDevices) {
      await picker.selectOption(id);
      // The URL changes before the selected group's form is committed in WebKit.
      await page.waitForFunction(
        (value) => document.getElementById("limit-device_limit")?.value === value,
        expectedDevices,
      );
      assert.equal(await picker.inputValue(), id);
      assert.equal(await devices.inputValue(), expectedDevices);
    }
    assert.equal(await devices.inputValue(), "20");
    await selectGroup(group.group_id, "4");
    const writes = () => entries("/admin/groups/" + group.group_id + "/limits").length;
    await click("从其他组复制");
    await dialog("从其他组复制限额").getByText("每人设备上限").waitFor();
    await check("跨组复制可预览差异", widths);
    await click("填入草稿");
    assert.equal(await devices.inputValue(), "20");
    assert.equal(writes(), 0);
    await click("放弃更改");
    assert.equal(await devices.inputValue(), "4");
    await devices.fill("101");
    await click("保存限额");
    assert.equal(writes(), 0);
    assert.equal(await devices.getAttribute("aria-invalid"), "true");
    await devices.fill("8");
    await selectGroup(defaults.group_id, "20");
    await selectGroup(group.group_id, "8");
    await click("站点信息");
    await click("使用限额");
    assert.equal(await picker.inputValue(), group.group_id);
    assert.equal(await devices.inputValue(), "8");
    await check("按角色组保存使用限额", widths);
    await click("保存限额");
    // The accessible name changes immediately to indicate pending work.
    // Only a confirmed save removes the draft controls.
    await page.locator(".rule-submit").waitFor({ state: "detached" });
    assert.equal(writes(), 1);
    assert.equal(group.limits.device_limit, 8);
    assert.equal(defaults.limits.device_limit, 20);

    await go("admin/users");
    const accountSearch = page.getByRole("searchbox", { name: "搜索账号" });
    await accountSearch.fill("reader");
    await page.waitForURL(/q=reader/);
    await text("reader");
    assert.match(await page.locator(".account-row").innerText(), /2\s*台设备/);
    await check("账号搜索与筛选不重复关键词", widths);
    await click("清空搜索");
    await page.waitForURL(/admin\/users$/);
    const filtered = page.waitForResponse((response) => response.url().includes("status=disabled"));
    await page.getByRole("combobox", { name: "筛选账号状态" }).selectOption("disabled");
    await page.waitForURL(/status=disabled/);
    await filtered;
    assert.equal(last("/admin/users").query.get("status"), "disabled");
    await text("没有符合条件的账号");
    await click("清除筛选");
    await page.waitForURL(/admin\/users$/);
    await text("reader");

    await go("admin/catalog");
    await text("没有录音的书");
    assert.equal(last("/operations/items").query.get("include_cover"), "true");
    assert.equal(last("/operations/items").query.get("library_id"), id(5));
    await page.setViewportSize({ width: 320, height: 720 });
    const bookSearch = page.getByRole("searchbox", { name: "搜索书名、作者、标签或编号" });
    await bookSearch.focus();
    assert.equal(await page.locator(".op-search .search-drops").count(), 0);
    await bookSearch.fill("没有录音");
    await text("共 1 本");
    assert.ok((await bookSearch.boundingBox()).width > 100);
    assert.equal(last("/operations/items").query.get("q"), "没有录音");
    assert.equal(last("/operations/items").query.get("library_id"), id(5));
    await bookSearch.fill("不存在的书名");
    await bookSearch.press("Enter");
    await page.getByText("当前书库中没有匹配的书目").waitFor();
    await click("清除筛选");
    await text("没有录音的书");
    assert.equal(await bookSearch.inputValue(), "");
    await bookSearch.fill(id(90));
    await bookSearch.press("Enter");
    await dialog("没有录音的书").waitFor();
    await click("关闭弹窗");
    await dialog("没有录音的书").waitFor({ state: "detached" });
    await bookSearch.fill("");
    await text("没有录音的书");
    console.log("✓ 小屏管理搜索、清除筛选与按编号直达书目");
    await click("多选");
    await click("选前 1 本");
    await text("已选 1 本");
    await click("退出多选");
    await click("筛选书目");
    await page.getByLabel("信息质量").selectOption("unrecorded");
    await text("共 1 本");
    await click("多选");
    await click("全选");
    await text("已选 1 本");
    await check("优先已有馆藏，筛选无录音版本并多选", widths);
    await click("退出多选");
    await go("admin/jobs?library=" + id(4));
    await text("还没有绑定目录");
    assert.equal(await button("开始扫描").count(), 0);
    await page.getByLabel("目标书库", { exact: true }).selectOption(id(3));
    await button("开始扫描").waitFor();
    assert.doesNotMatch(
      await page.locator(".scan-settings").innerText(),
      /新书自动发布|新书需审核|增量扫描|一本书放一个文件夹|如何放置音频|收起说明/,
    );
    await click("扫描设置");
    await dialog("扫描设置").waitFor();
    await page.getByRole("switch", { name: "新书需要审核" }).waitFor();
    await click("有声书识别");
    assert.equal(await subtitles.count(), 0);
    await page.getByRole("link", { name: "全站扫描设置" }).waitFor();
    await click("上移目录结构");
    const example = page.getByText("书库目录示例", { exact: true });
    await example.click();
    await text("三体{张三}/");
    await text("0001 科学边界.mp3");
    await text("cover.jpg");
    await text("desc.txt");
    await check("书库识别优先级与目录示例", widths);
    await example.click();
    await click("保存设置");
    await dialog("扫描设置").waitFor({ state: "detached" });
    await text("识别规则已保存，下次扫描时生效");
    const saved = last("/operations/libraries/" + id(3) + "/review").body;
    assert(!Object.hasOwn(saved, "parse_subtitle") && !Object.hasOwn(saved, "scanner_parse_subtitle"));
    assert.deepEqual(saved.metadata_precedence.slice(0, 2), ["audioMetatags", "folderStructure"]);
    await click("扫描设置");
    await dialog("扫描设置").waitFor();
    await click("有声书识别");
    assert.equal(await subtitles.count(), 0);
    assert.equal(rules.scanner_parse_subtitle, true);
    await click("恢复 ABS 默认顺序");
    await click("取消");
    assert.equal(last("/jobs").query.get("hide_unchanged"), "true");
    await page.getByRole("switch", { name: "显示无变化的自动扫描" }).click();
    await text("自动扫描 · 无变化");
    await page.locator(".toast-note").first().waitFor({ state: "detached" });
    await check("绑定的长目录与自动扫描记录", widths);
    const path = page.locator(".scan-path summary");
    await path.click();
    assert.match(await page.locator(".scan-path p").innerText(), /(长目录){12}/);
    await path.click();
    assert(entries("/jobs").every((call) => call.method === "GET"));
    await page.locator(".job-entry").first().click();
    await click("执行记录与诊断");
    const cause = page.getByText("音频未通过检测，请检查文件格式与完整性");
    await cause.waitFor();
    await cause.click();
    await text("PROBE_REJECTED");
    await check("扫描文件显示中文原因，可展开原始错误码", widths);
    await click("关闭弹窗");

    await testCleanupSlide(page);

    await go("admin/audit");
    await click("日志清理");
    assert.equal(last("/admin/events").query.get("scope"), "important");
    await click("预览清理范围");
    await dialog("确认清理范围").waitFor();
    assert.equal(entries("/admin/events/cleanup").length, 1);
    assert.deepEqual(last("/admin/events/cleanup").body, { days: 7 });
    await check("清理前的二次确认", widths);
    await click("确认清理");
    await dialog("日志清理").waitFor({ state: "detached" });
    assert.deepEqual(last("/admin/events/cleanup").body, { days: 7, confirm: true, through: 5, expected: 2 });
    await click("查看全部 2 条");
    await page.locator(".audit-entry").first().waitFor();
    assert.equal(last("/admin/events").query.get("scope"), "all");
    await site.test({ page, button, go, check, text, last });

    await go("reader/personal?tab=security");
    await text("当前设备");
    await button("有效设备").press("ArrowRight");
    await click("删除设备 旧平板");
    await click("确认删除");
    await text("暂无已撤销设备");
    assert.equal(last("/devices/" + id(41)).method, "DELETE");
    await click("清空安全记录");
    await click("确认清空");
    await text("暂无安全记录");
    const deleted = entries("/me/security-events").find((call) => call.method === "DELETE");
    assert.equal(deleted.query.get("through"), "5");
    assert.equal(entries("/admin/events/cleanup").length, 2);
    await check("设备与个人记录独立清理", widths);
  }
  return { respond, test };
}
