import assert from "node:assert/strict";

// Mock external images at the browser boundary. Never contact a real image host.
export async function testEntityAvatars({ page, go, button, check, id, state }) {
  const author = { entity_id: id(6901), name: "山月", item_count: 2 };
  const narrator = { entity_id: id(6902), name: "山月", item_count: 1 };
  const series = { entity_id: id(6903), name: "夜话", item_count: 1 };
  const direct = "https://portraits.invalid/icon.png?v=1&size=256";
  const png = Buffer.from(
    await page.evaluate(() => {
      const canvas = document.createElement("canvas");
      canvas.width = 540;
      canvas.height = 360;
      const ctx = canvas.getContext("2d");
      const gradient = ctx.createLinearGradient(0, 0, 540, 360);
      gradient.addColorStop(0, "#14456c");
      gradient.addColorStop(1, "#e9c56a");
      ctx.fillStyle = gradient;
      ctx.fillRect(0, 0, 540, 360);
      return canvas.toDataURL().split(",")[1];
    }),
    "base64",
  );
  const image = { contentType: "image/png", body: png };
  const patterns = [
    "**/api/v1/discovery/entities?**",
    "**/api/v1/admin/entities/*/avatar",
    "**/api/v1/discovery/avatars/*",
    "https://portraits.invalid/**",
  ];
  let showMany = false;
  let broken = false;
  let writes = 0;
  let conflict = false;
  let failure = false;
  const slow = Promise.withResolvers();
  await page.route(patterns[0], (route) => {
    const kind = new URL(route.request().url()).searchParams.get("kind");
    const row = { authors: author, narrators: narrator, series }[kind];
    const items = showMany
      ? [
          row,
          ...["云舟", "长名字".repeat(40), "8082Audio", "CV云浅", "半坛醋"].map((name, i) => ({
            name,
            entity_id: id(6970 + i),
            item_count: 9999,
          })),
        ]
      : [row];
    return route.fulfill({ json: { items, next_cursor: null } });
  });
  await page.route(patterns[1], async (route) => {
    const request = route.request();
    const target = [author, narrator].find((person) => request.url().includes(person.entity_id));
    assert(target);
    assert.equal(request.headers()["if-match"], '"' + (target.avatar?.avatar_id ?? "default") + '"');
    writes++;
    if (conflict) {
      conflict = false;
      delete target.avatar;
      return route.fulfill({ status: 409, json: { code: "AVATAR_CHANGED", message: "头像已被其他人修改" } });
    }
    if (failure) {
      failure = false;
      return route.fulfill({ status: 503, json: { code: "TEMPORARY_UNAVAILABLE" } });
    }
    if (request.method() === "DELETE") {
      delete target.avatar;
      return route.fulfill({ status: 204 });
    }
    assert.equal(request.method(), "PUT");
    const upload = request.headers()["content-type"] === "image/jpeg";
    if (!upload) assert.deepEqual(request.postDataJSON(), { url: direct });
    target.avatar = { avatar_id: id(6904 + writes), url: upload ? null : direct };
    return route.fulfill({ json: target.avatar });
  });
  await page.route(patterns[2], (route) => route.fulfill(image));
  await page.route(patterns[3], async (route) => {
    assert.equal(route.request().headers().referer, undefined);
    if (route.request().url().endsWith("slow")) {
      await slow.promise;
    }
    if (broken) return route.fulfill({ status: 404 });
    return route.fulfill(image);
  });

  await go("reader/entities/authors");
  const edit = (role) => button("修改" + role + "「山月」的头像");
  const dialog = page.getByRole("dialog");
  const field = page.getByLabel("图片地址", { exact: true });
  const close = () => dialog.waitFor({ state: "detached" });
  const visible = () => page.waitForFunction(() => document.querySelector(".index-icon img")?.naturalWidth);
  await edit("作者").waitFor();
  await check("作者头像和书目入口", [320, 390, 1440]);
  await edit("作者").tap();
  await dialog.getByText("修改作者头像").waitFor();
  await page.locator('input[aria-label="头像图片"]').setInputFiles({
    name: "landscape.png",
    mimeType: "image/png",
    buffer: png,
  });
  const preview = page.locator(".avatar-preview canvas");
  await preview.press("ArrowLeft");
  await page.getByLabel("缩放头像").press("ArrowRight");
  const crop = await preview.evaluate((node) => node.toDataURL());
  await button("图片直链").click();
  await field.fill("http://portraits.invalid/a.png");
  await dialog.getByRole("alert").waitFor();
  assert(await button("保存头像").isDisabled());
  await button("上传图片").click();
  assert.equal(await preview.evaluate((node) => node.toDataURL()), crop);
  failure = true;
  await button("保存头像").click();
  await dialog.getByRole("alert").waitFor();
  assert(!author.avatar);
  await button("保存头像").click();
  await close();
  await visible();
  assert.equal(author.avatar.url, null);
  await page.reload();
  await visible();
  await page.locator(".index-link").click();
  await page.waitForURL(/author_id=/);
  assert(page.url().includes(author.entity_id));

  await go("reader/entities/narrators");
  await edit("演播者").click();
  assert.equal(await button("恢复默认头像").count(), 0);
  await button("图片直链").click();
  const pending = page.waitForRequest("https://portraits.invalid/slow");
  await field.fill("https://portraits.invalid/slow");
  await pending;
  await field.fill("not-a-url");
  slow.resolve();
  await dialog.getByRole("alert").waitFor();
  assert(await button("保存头像").isDisabled());
  broken = true;
  await field.fill(direct);
  await button("重试预览").waitFor();
  assert(await button("保存头像").isDisabled());
  broken = false;
  await button("重试预览").click();
  await page.getByAltText("头像预览").waitFor();
  await check("直链头像预览", [320, 390, 1024]);
  await button("保存头像").click();
  await close();
  await visible();
  assert.equal(narrator.avatar.url, direct);
  assert.equal(author.avatar.url, null);
  await edit("演播者").click();
  assert.equal(await field.inputValue(), direct);
  await button("恢复默认头像").click();
  await button("取消").click();
  assert.equal(narrator.avatar.url, direct);
  broken = true;
  await page.reload();
  await page.locator(".index-icon .index-initial").waitFor();
  await edit("演播者").click();
  await button("恢复默认头像").click();
  await button("确认恢复").click();
  await close();
  assert(!narrator.avatar);
  await go("reader/entities/series");
  await page.locator(".index-link").waitFor();
  assert.equal(await page.locator(".index-edit").count(), 0);

  state.admin = false;
  await go("reader/entities/authors");
  await page.reload();
  await visible();
  assert.equal(await page.locator(".index-edit").count(), 0);
  await page.locator(".index-link").click();
  await page.waitForURL(/author_id=/);
  state.admin = true;
  await page.reload();
  await go("reader/entities/authors");
  await edit("作者").click();
  await button("恢复默认头像").click();
  conflict = true;
  await button("确认恢复").click();
  await close();
  await page.locator(".index-icon .index-initial").waitFor();
  assert.equal(writes, 5);
  showMany = true;
  await page.reload();
  const cards = page.locator(".people-index .index-entry");
  await cards.nth(5).waitFor();
  await check("人物卡片、首字占位与超长名称", [320, 390, 768, 1440]);
  const screen = page.viewportSize();
  for (const width of [320, 390, 768, 1440]) {
    await page.setViewportSize({ width, height: 844 });
    const sizes = await cards.evaluateAll((els) =>
      els.map((el) => [
        el.offsetTop,
        el.querySelector(".index-icon").clientWidth,
        el.scrollWidth - el.clientWidth,
      ]),
    );
    const columns = sizes.filter(([top]) => top === sizes[0][0]).length;
    // The tablet accommodates fewer cards when the user increases text to 150%.
    if (width < 500) assert.equal(columns, 2);
    else if (width === 768) assert(columns >= (state.font >= 150 ? 2 : 3));
    else assert(columns >= 4);
    assert(sizes.every(([, avatar, extra]) => avatar >= 72 && extra <= 1));
  }
  assert.equal(await cards.nth(4).locator(".index-initial").getAttribute("data-initial"), "云");
  await page.setViewportSize(screen);
  showMany = false;
  for (const pattern of patterns) await page.unroute(pattern);
  console.log("✓ 作者与演播者头像、裁剪、直链验证、过期预览、恢复、读者权限和多人编辑");
}
