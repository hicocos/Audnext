import assert from "node:assert/strict";
import { createHash } from "node:crypto";

// Simulate a cancelled read and a lost write receipt. The browser must not
// submit a second install or repeat a potentially single-use signed download.
export async function testPluginRecovery({ page, go, check, button, id }) {
  const path = "/api/v1/admin/plugin-packages";
  const pattern = "**" + path + "**";
  const spec = {
    schema_version: 1,
    id: "read-only-example",
    version: "1.1.0",
    author: "测试",
    name: "只读书架导出",
    description: "返回已发布的书目。",
    permissions: ["catalog.read"],
    endpoints: [{ name: "list", fields: [{ name: "title", source: "title" }], sort: "title_asc", limit: 20 }],
  };
  const raw = JSON.stringify(spec);
  const pkg = { ...spec, digest: createHash("sha256").update(raw).digest("hex") };
  const temporaryLink = "https://files.example.org/once?sig=temporary";
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  let reads = 0;
  let localReads = 0;
  let writes = 0;
  let installed;
  await page.route(pattern, async (route) => {
    const req = route.request();
    const part = new URL(req.url()).pathname.slice(path.length);
    const ok = (json) => route.fulfill({ json });
    if (req.method() === "GET") return ok({ items: installed ? [installed] : [] });
    if (part === "/inspect/link") {
      assert.equal(req.postDataJSON().url, temporaryLink);
      reads++;
      if (reads === 1) await gate;
      return ok({ raw, package: pkg, installed: null, action: "install" });
    }
    if (part === "/inspect") {
      localReads++;
      assert.equal(req.postDataJSON().package, raw);
      return ok({ raw, package: pkg, installed, action: installed ? "unchanged" : "install" });
    }
    assert.equal(part, "");
    assert.equal(req.method(), "POST");
    assert(!req.postData().includes("temporary"));
    assert.equal(req.postDataJSON().digest, pkg.digest);
    writes++;
    installed = { ...pkg, enabled: false, revision: id(204) };
    return route.abort("failed");
  });
  const link = page.getByLabel("插件直链", { exact: true });
  await go("admin/plugins");
  await button("直链加载").click();
  await link.fill(temporaryLink);
  await Promise.all([
    page.waitForRequest((r) => r.url().endsWith("/inspect/link")),
    button("读取并检查").click(),
  ]);
  await button("取消读取").click();
  await button("本地上传").click();
  release();
  await page.locator(".plugin-drop").waitFor();
  const file = page.locator('.plugin-drop input[type="file"]');
  await file.setInputFiles({ name: "large.zip", mimeType: "application/zip", buffer: Buffer.alloc(131073) });
  await page.getByRole("alert").filter({ hasText: "128 KiB" }).waitFor();
  await file.setInputFiles({
    name: "other.json",
    mimeType: "application/json",
    buffer: Buffer.from('{"other":true}'),
  });
  await page.getByRole("alert").filter({ hasText: "未找到插件" }).waitFor();
  await page.locator("summary").filter({ hasText: "校验文件" }).click();
  const digest = page.getByLabel("预期文件摘要", { exact: true });
  await digest.fill("0".repeat(64) + "  sample.json");
  await file.setInputFiles({ name: "sample.json", mimeType: "application/json", buffer: Buffer.from(raw) });
  await page.getByRole("alert").filter({ hasText: "停止上传" }).waitFor();
  await digest.fill("");
  assert.equal(localReads, 0);
  assert.equal(reads, 1);
  await page.locator("summary").filter({ hasText: "粘贴 JSON" }).click();
  await page.getByLabel("清单内容", { exact: true }).fill(raw);
  await button("读取并检查").click();
  await button("确认安装").waitFor();
  await button("重新选择").click();
  await page.getByRole("dialog").getByRole("button", { name: "直链加载" }).click();
  await link.fill(temporaryLink);
  await button("读取并检查").click();
  await button("确认安装").click();
  await button("重新核对状态").waitFor();
  await check("安装回执丢失，核对当前状态", [320, 1024]);
  await button("重新核对状态").click();
  await button("查看插件").click();
  await page.getByRole("dialog").getByText("/extensions/read-only-example/list", { exact: true }).waitFor();
  assert.equal(writes, 1);
  assert.equal(localReads, 2);
  assert.equal(reads, 2);
  await button("关闭弹窗").click();
  await page.unroute(pattern);
}
