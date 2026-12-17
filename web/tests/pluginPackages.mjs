import { testPluginRecovery } from "./pluginRecovery.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { guideDraft, guideSettings } from "../src/lib/mediaNotice.ts";

export async function testPluginPackages({ page, go, check, button, text, site, id }) {
  const path = "/api/v1/admin/plugin-packages";
  const pattern = "**" + path + "**";
  const file = {
    schema_version: 2,
    id: "site-policy",
    version: "1.2.3",
    name: "测试站点策略",
    author: "测试人员",
    description: "仅对获准的客户端提供音频，书架与进度不受影响。",
    permissions: ["media.restrict"],
    endpoints: [],
    media: { playback: ["bound_app"], download: [], active_session: true, message: "仅在已登记的设备上收听" },
  };
  const raw = JSON.stringify(file);
  const relaxed = {
    ...file,
    version: "1.3.0",
    media: { ...file.media, playback: ["web", "bound_app"], active_session: false },
  };
  const replacement = JSON.stringify(relaxed);
  const pkg = { ...file, digest: createHash("sha256").update(raw).digest("hex") };
  const url = "https://files.example.org/audio?signature=test-secret#sha256=" + pkg.digest;
  const expected = {
    message: "到客户端继续收听",
    open_url: "https://app.example.org/read/{item_id}",
    download_url: "https://app.example.org/download",
    home_action: "app",
  };
  let row;
  let serial = 101;
  let requests = 0;
  let readiness = 0;
  let enableWrites = 0;
  await page.route(pattern, async (route) => {
    const request = route.request();
    const method = request.method();
    const body = request.postData() ? request.postDataJSON() : undefined;
    const part = new URL(request.url()).pathname.slice(path.length);
    const ok = (json, status = 200) => route.fulfill({ json, status });
    if (part.endsWith("/readiness")) {
      readiness++;
      return ok({
        revision: row.revision,
        app_listener: false,
        recent_playback: false,
        needs_confirmation: true,
        sessions_to_close: 3,
        active_transfers: 2,
        leases_to_release: 1,
        web_playback: false,
        web_download: false,
        conflict: null,
      });
    }
    if (method === "GET") return ok({ items: row ? [row] : [], app_listener: false });
    if (part === "/inspect/link") {
      requests++;
      if (body.url !== url) return ok({ code: "INVALID_PLUGIN_LINK", message: "请填写公网直链" }, 422);
      assert.equal(body.sha256, pkg.digest);
      return ok({
        package: pkg,
        installed: null,
        raw,
        verified_digest: true,
        file_digest: pkg.digest,
        action: "install",
      });
    }
    if (part === "/inspect") {
      if (body.package === replacement)
        return ok({
          package: { ...relaxed, digest: createHash("sha256").update(replacement).digest("hex") },
          installed: row,
          action: "update",
          expansion: { playback: ["web"], download: [], removes_session_check: true },
        });
      assert.equal(body.package, raw);
      return ok({ package: pkg, installed: row, action: row ? "unchanged" : "install" });
    }
    if (!part && method === "POST") {
      assert.deepEqual(body, { package: raw, digest: pkg.digest, expected_revision: null });
      row = { ...pkg, revision: id(++serial), enabled: false };
      return ok(row);
    }
    if (part === "/" + file.id && method === "DELETE") {
      assert.equal(request.headers()["if-match"], '"' + row.revision + '"');
      assert(!row.enabled);
      row = undefined;
      return route.fulfill({ status: 204 });
    }
    assert.equal(method, "PUT");
    assert.equal(body.expected_revision, row.revision);
    if (part.endsWith("/settings")) {
      assert.deepEqual(body.settings, guideDraft(expected));
      row.settings = guideSettings(body.settings);
    } else {
      assert.equal(body.enabled, !row.enabled);
      if (body.enabled) {
        enableWrites++;
        assert.equal(body.confirm_access_risk, true);
      }
      row.enabled = body.enabled;
      site.web_playback = !row.enabled;
      site.web_download = !row.enabled;
      site.media_notice = row.enabled ? expected : undefined;
    }
    row.revision = id(++serial);
    // Server applied the policy but the connection dropped before receipt.
    if (body.enabled) return route.abort("failed");
    return ok(row);
  });
  const dialog = page.getByRole("dialog");
  const card = page.locator(".plugin-row").filter({ hasText: file.name });
  const toggle = card.getByRole("switch");
  const link = page.getByLabel("插件直链", { exact: true });
  const widths = [320, 390, 1024];
  await go("admin/plugins");
  const abs = page.locator(".plugin-row").filter({ hasText: "Audiobookshelf 协议兼容层" });
  await abs.getByRole("button", { name: "配置与详情" }).click();
  const help = dialog.getByRole("link", { name: "打开连接说明" });
  await help.waitFor();
  assert.equal(await help.getAttribute("href"), new URL("/abs", page.url()).href);
  await dialog.getByRole("button", { name: "复制服务器地址" }).waitFor();
  await check("Audiobookshelf 连接说明", widths);
  await button("关闭弹窗").click();
  await button("直链加载").click();
  await link.fill("http://example.org");
  await button("读取并检查").click();
  await dialog.getByRole("alert").waitFor();
  assert.equal(requests, 0);
  await link.fill("https://127.0.0.1");
  await button("读取并检查").click();
  await text("请填写公网直链");
  await link.fill(url);
  assert(!(await link.inputValue()).includes("test-secret"));
  await button("显示").click();
  assert.equal(await link.inputValue(), url);
  await link.blur();
  assert(!(await link.inputValue()).includes("test-secret"));
  await check("插件直链加载与本地上传", widths);
  await button("读取并检查").click();
  await button("确认安装").waitFor();
  await text("未配置 App 入口");
  assert(!(await dialog.innerText()).includes("test-secret"));
  assert.equal(
    await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]).includes("test-secret")),
    false,
  );
  await check("外部插件权限与摘要", widths);
  await button("确认安装").click();
  await button("配置网页引导").waitFor();
  await check("安装完成与下一步", widths);
  await button("完成").click();
  await toggle.waitFor();
  assert.equal(requests, 2);
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  await card.getByRole("button", { name: "配置与详情" }).click();
  await check("插件版本及更新入口", widths);
  await button("网页引导").click();
  await button("续听引导").click();
  await button("撤销替换").click();
  await page.getByLabel("提示文字", { exact: true }).fill(expected.message);
  await page
    .getByLabel("打开 App 的 HTTPS 链接", { exact: true })
    .fill("https://app.example.org/read?token=private");
  assert(await button("保存提示").isDisabled());
  assert.equal(await button("用真实书目试扫").count(), 0);
  const appAddress = page.getByLabel("打开 App 的 HTTPS 链接", { exact: true });
  await appAddress.fill(expected.open_url.replace("{item_id}", id(4)));
  await button("用书目占位符替换 UUID").click();
  assert.equal(await appAddress.inputValue(), expected.open_url);
  await button("撤销替换").click();
  assert((await appAddress.inputValue()).includes(id(4)));
  await appAddress.fill("https://app.example.org/read");
  await button("在末尾加入书目编号").click();
  assert.equal(await appAddress.inputValue(), expected.open_url);
  await page.getByLabel("下载 App 的 HTTPS 链接", { exact: true }).fill(expected.download_url);
  await page.getByRole("switch", { name: "首页显示 App 入口" }).click();
  await check("媒体策略配置", widths);
  await button("用真实书目试扫").click();
  const picker = page.getByRole("dialog", { name: "选择试扫书目" });
  await picker.locator(".guide-pick").first().waitFor();
  await picker.getByRole("button", { name: "下一页" }).click();
  await picker.getByRole("button", { name: /第二页书目/ }).waitFor();
  await picker.getByRole("searchbox").fill("未找到");
  await picker.getByRole("button", { name: "搜索书目" }).click();
  await picker.getByText(/没有匹配的可用书目/).waitFor();
  await picker.getByRole("searchbox").fill("新搜索");
  await picker.getByRole("button", { name: "搜索书目" }).click();
  await picker.getByRole("button", { name: /最新结果/ }).click();
  const trial = page.getByRole("dialog", { name: "扫码打开本书" });
  await trial.getByRole("img", { name: "书目试扫二维码" }).waitFor();
  assert.equal(await trial.locator("code").innerText(), "https://app.example.org/read/" + id(4));
  await check("停用中选书试扫，不发布草稿", widths);
  await trial.getByRole("button", { name: "放大二维码" }).click();
  const enlarged = page.getByRole("dialog", { name: "查看二维码", exact: true });
  await enlarged.getByRole("img", { name: "书目试扫二维码" }).waitFor();
  await page.setViewportSize({ width: 568, height: 320 });
  await page.waitForFunction(() => {
    const rect = document.querySelector(".app-qr-stage svg")?.getBoundingClientRect();
    return (
      rect &&
      rect.top >= 0 &&
      rect.bottom <= innerHeight &&
      rect.height > 250 &&
      Math.abs(rect.width - rect.height) < 1
    );
  });
  await page.keyboard.press("Escape");
  await enlarged.waitFor({ state: "detached" });
  await page.setViewportSize({ width: 1024, height: 844 });
  await trial.getByRole("button", { name: "更换书目" }).waitFor();
  await page.keyboard.press("Escape");
  await trial.waitFor({ state: "detached" });
  assert.equal(await page.locator("dialog[open]").count(), 1);
  await page.getByLabel("提示文字", { exact: true }).waitFor();
  assert(!row.settings && !row.enabled);
  await button("关闭弹窗").click();
  await button("继续编辑").click();
  assert.equal(await page.getByLabel("提示文字", { exact: true }).inputValue(), expected.message);
  await Promise.all([page.waitForResponse((r) => r.url().endsWith(path)), button("保存提示").click()]);
  assert.deepEqual(row.settings, expected);
  await button("权限与版本").click();
  await button("更新插件").click();
  await dialog.getByRole("button", { name: "本地上传" }).click();
  await dialog
    .locator('input[type="file"]')
    .setInputFiles({ name: "test.json", mimeType: "application/json", buffer: Buffer.from(raw) });
  await text("已安装相同的插件包，无需重复安装。");
  await button("关闭弹窗").click();
  await toggle.click();
  const consent = page.getByRole("checkbox", { name: /所有账号都可能无法播放/ });
  await consent.waitFor();
  assert(await button("确认启用").isDisabled());
  await check("启用前检查与风险确认", widths);
  await page.locator("summary").filter({ hasText: "如何完成 App 试播" }).click();
  await page.locator("summary").filter({ hasText: "Docker Compose 入口示例" }).click();
  await page.getByRole("button", { name: "复制配置示例" }).waitFor();
  assert((await page.locator("dialog pre").innerText()).includes("deploy/docker/compose.app.yaml"));
  await check("首次试播与部署示例", [320, 1024]);
  await consent.check();
  await button("重新检查").click();
  await page.waitForFunction(() => document.querySelector(".plugin-risk input")?.checked === false);
  assert.equal(readiness, 2);
  await consent.check();
  await button("确认启用").click();
  await card.locator('[role="switch"][aria-checked="true"]').waitFor();
  assert.equal(enableWrites, 1);
  await card.getByRole("button", { name: "配置与详情" }).click();
  assert(await button("卸载插件").isDisabled());
  await button("更新插件").click();
  await dialog.getByRole("button", { name: "本地上传" }).click();
  await dialog.locator('input[type="file"]').setInputFiles({
    name: "relaxed.abplugin.json",
    mimeType: "application/json",
    buffer: Buffer.from(replacement),
  });
  await text("此更新会扩大音频权限");
  assert(await button("确认更新").isDisabled());
  await page.getByRole("checkbox", { name: /同意扩大音频访问权限/ }).check();
  assert(await button("确认更新").isEnabled());
  await check("在用插件更新时扩大权限须单独确认", [320, 1024]);
  await button("关闭弹窗").click();
  await go("reader");
  const shortcut = page.locator(".spot-actions").getByRole("link", { name: "打开 App" });
  await shortcut.waitFor();
  assert.equal(await shortcut.getAttribute("href"), "https://app.example.org/read/" + id(4));
  assert.equal(await page.locator(".spot-actions").getByRole("button", { name: "下载 App" }).count(), 0);
  await check("首页自定义打开入口", widths);
  await go("reader/book/" + id(4));
  await page.getByText(expected.message, { exact: true }).first().waitFor();
  const open = page.getByRole("link", { name: "打开 App" });
  await open.waitFor();
  assert.equal(await open.getAttribute("href"), "https://app.example.org/read/" + id(4));
  assert.equal(await button("下载音轨").count(), 0);
  assert.equal(await button("开始收听").count(), 0);
  await check("站点收听提示与打开客户端", widths);
  await button("下载 App").click();
  await dialog.getByRole("img", { name: "App 下载二维码" }).waitFor();
  assert.equal(await dialog.getByRole("link").getAttribute("href"), expected.download_url);
  await check("客户端下载二维码", widths);
  await page.setViewportSize({ width: 800, height: 360 });
  await page.waitForFunction(() => {
    const code = document.querySelector(".app-qr-preview svg[role=img]");
    return code && code.clientHeight <= code.closest(".glass-scroll").clientHeight;
  });
  await button("放大二维码").click();
  await enlarged.getByRole("img", { name: "App 下载二维码" }).waitFor();
  await button("关闭大图").click();
  await enlarged.waitFor({ state: "detached" });
  assert.equal(await dialog.getByRole("link").getAttribute("href"), expected.download_url);
  await page.setViewportSize({ width: 1024, height: 844 });
  await button("关闭弹窗").click();
  await go("admin/plugins");
  await toggle.click();
  await button("确认停用").click();
  await card.locator('[role="switch"][aria-checked="false"]').waitFor();
  await card.getByRole("button", { name: "配置与详情" }).click();
  await button("卸载插件").click();
  await button("确认卸载").click();
  await card.waitFor({ state: "detached" });
  assert.equal(row, undefined);
  await page.unroute(pattern);
  delete site.web_download;
  delete site.media_notice;
  await testPluginRecovery({ page, go, check, button, id });
}
