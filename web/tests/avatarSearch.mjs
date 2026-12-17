import assert from "node:assert/strict";

export async function testAvatarSearch({ page, go, check, id, state }) {
  const calls = [];
  let enabled = true,
    reads = 0,
    writes = 0,
    images = 0;
  const slow = Promise.withResolvers();
  const firstPage = Promise.withResolvers();
  const image = "https://avatars.invalid/person.png";
  const title = "云舟";
  const pattern = [
    "**/api/v1/admin/plugins",
    "**/api/v1/admin/plugins/avatar-search",
    "**/api/v1/discovery/entities?**",
    "**/api/v1/admin/entities/*/avatar/search",
    "https://avatars.invalid/**",
    "**/api/v1/admin/entities/*/avatar",
    "**/api/v1/discovery/avatars/*",
    "**/api/v1/admin/entities/*/avatar/previews/*",
  ];
  const png = Buffer.from(
    await page.evaluate(() => {
      const canvas = document.createElement("canvas");
      canvas.width = 220;
      canvas.height = 340;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = "#b37a41";
      ctx.fillRect(0, 0, 220, 340);
      ctx.fillStyle = "#7551aa";
      ctx.fillRect(0, 0, 110, 170);
      return canvas.toDataURL().split(",")[1];
    }),
    "base64",
  );
  const blank = Buffer.from(
    await page.evaluate(() => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 80;
      return canvas.toDataURL().split(",")[1];
    }),
    "base64",
  );
  let previews = 0;
  let recoverImage = false;
  let recoverSource = false;
  const sample = {
    source_url: "https://example.org/people/1",
    image_url: image,
    name: title,
    detail: "《山海集》作者",
  };
  const author = { name: title, item_count: 1, entity_id: id(7120) };
  const narrator = { ...author, entity_id: id(7121) };
  const api = (route, json, status = 200) => route.fulfill({ status, json });
  await page.route(pattern[0], (route) => {
    reads++;
    return api(route, {
      items: [
        { id: "audiobookshelf", enabled: true },
        { id: "avatar-search", enabled },
      ],
    });
  });
  await page.route(pattern[1], (route) => {
    assert.equal(route.request().method(), "PUT");
    assert.deepEqual(route.request().postDataJSON(), { enabled: !enabled });
    enabled = !enabled;
    return api(route, { id: "avatar-search", enabled });
  });
  await page.route(pattern[2], (route) => {
    const kind = new URL(route.request().url()).searchParams.get("kind");
    return api(route, { items: [kind === "authors" ? author : narrator], next_cursor: null });
  });
  await page.route(pattern[3], async (route) => {
    assert.equal(route.request().method(), "POST");
    const body = route.request().postDataJSON();
    calls.push(body);
    if (body.source === "qingting" || body.source === "weibo") return api(route, { items: [] });
    if (body.source === "baike" && body.query === "暂停访问")
      return api(route, { code: "AVATAR_SOURCE_PAUSED", message: "来源需要验证，已暂停访问" }, 502);
    if (body.query === "对照两图") {
      if (body.source === "qimao")
        return api(route, { items: [{ ...sample, detail: "书名匹配 · 《湖畔春秋》" }] });
      if (body.source === "baike")
        return api(route, {
          items: [
            {
              ...sample,
              detail: "网络作家 · 词条配图",
              source_url: "https://example.org/entry/42",
              image_url: image + "?entry",
            },
          ],
        });
      return api(route, { items: [] });
    }
    if (body.source === "qidian" && body.query === "作者没有头像")
      return api(route, { items: [], matched_title: "湖畔春秋" });
    if (body.source === "qidian" && body.query === "按作品核对")
      return api(route, { items: [{ ...sample, detail: "书名匹配 · 《湖畔春秋》" }] });
    if (body.source === "bangumi" && body.query === "比较头像")
      return api(route, {
        items: ["云舟", "蓝色长名字".repeat(9), "山月"].map((name, i) => ({
          ...sample,
          name,
          image_url: image + "?pick=" + i,
          source_url: "https://example.org/people/" + i,
        })),
      });
    if (
      ["baike", "zongheng", "ximalaya", "qidian", "kujiang", "qimao"].includes(body.source) &&
      body.query === "备用预览"
    )
      return api(route, {
        items: [
          { ...sample, image_url: image + "?unreachable" + body.source, preview_id: id(7130 + previews) },
        ],
      });
    if (body.query === "空白占位") return api(route, { items: [{ ...sample, image_url: image + "?blank" }] });
    if (body.query === "https://bgm.tv/person/123")
      return api(route, {
        items: [{ ...sample, preview_id: id(7130), image_url: "https://external.invalid/cors-denied.jpg" }],
      });
    if (body.query === "旧姓名") {
      await slow.promise;
      return api(route, { items: [{ ...sample, name: "过期的结果", image_url: image + "?stale" }] });
    }
    if (
      body.source === "baike" ||
      body.source === "bangumi" ||
      body.source === "qidian" ||
      body.source === "heiyan" ||
      body.source === "kujiang" ||
      body.source === "qimao" ||
      body.source === "tadu" ||
      body.source === "17k" ||
      body.source === "yuewen"
    ) {
      return api(route, { items: [] });
    }
    if (body.source === "ximalaya") {
      if (body.query.includes("album/"))
        return api(route, { items: [{ ...sample, detail: "专辑所属主播", image_url: image + "?album" }] });
      if (body.page === 2) return api(route, { items: [sample] });
      return api(route, { items: [], next_page: 2 });
    }
    if (body.source === "zongheng") {
      if (recoverSource) return api(route, { items: [] });
      await firstPage.promise;
      return api(route, { code: "AVATAR_SOURCE_TIMEOUT", message: "来源响应超时" }, 504);
    }
    if (body.source === "openlibrary")
      return api(route, {
        items: [{ ...sample, source_url: "https://example.org/people/2", image_url: image + "?missing" }],
      });
    return api(route, { items: [{ ...sample, credit_url: "https://example.org/license" }] });
  });
  await page.route(pattern[4], (route) => {
    const request = route.request();
    assert(!request.headers().referer);
    assert(!request.headers().cookie);
    assert(!request.url().includes("stale"));
    images++;
    const missing =
      request.url().includes("unreachable") || (request.url().includes("missing") && !recoverImage);
    return route.fulfill({
      status: missing ? 404 : 200,
      headers: { "access-control-allow-origin": "*", "cache-control": "no-store" },
      contentType: "image/png",
      body: missing ? Buffer.alloc(0) : request.url().includes("blank") ? blank : png,
    });
  });
  await page.route(pattern[5], (route) => {
    assert.equal(route.request().headers()["content-type"], "image/jpeg");
    assert.equal(route.request().headers()["if-match"], '"default"');
    assert.equal(route.request().method(), "PUT");
    assert(route.request().url().includes(narrator.entity_id));
    writes++;
    narrator.avatar = { avatar_id: id(7122), url: null };
    return api(route, narrator.avatar);
  });
  await page.route(pattern[6], (route) => route.fulfill({ contentType: "image/png", body: png }));

  await page.route(pattern[7], (route) => {
    assert(
      route
        .request()
        .url()
        .endsWith("/admin/entities/" + author.entity_id + "/avatar/previews/" + id(7130 + previews)),
    );
    assert.equal(route.request().method(), "GET");
    previews++;
    return route.fulfill({ contentType: "image/png", body: png, headers: { "cache-control": "no-store" } });
  });

  const dialog = page.getByRole("dialog");
  const button = (name) => dialog.getByRole("button", { name, exact: true });
  const edit = (role) => page.getByRole("button", { name: "修改" + role + "「云舟」的头像" });
  const query = dialog.getByRole("searchbox");
  const source = dialog.getByLabel("查找来源");
  const close = async () => {
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
  };
  const toggle = async (yes) => {
    await go("admin/plugins");
    const plugin = page.getByRole("switch", { name: "启用人物头像搜索" });
    await plugin.click();
    await button(yes ? "确认启用" : "确认停用").click();
    await dialog.waitFor({ state: "detached" });
    assert.equal(enabled, yes);
    assert.equal(
      await page.getByRole("switch", { name: /启用Audiobookshelf/ }).getAttribute("aria-checked"),
      "true",
    );
  };
  await toggle(false);
  await go("reader/entities/authors");
  const disabled = page.waitForResponse((res) => res.url().endsWith("/admin/plugins"));
  await edit("作者").click();
  await disabled;
  await button("图片直链").waitFor();
  assert.equal(await button("找头像").count(), 0);
  await close();
  await toggle(true);
  await go("reader/entities/authors");
  await edit("作者").click();
  await button("找头像").click();
  assert.equal(await query.inputValue(), title);
  assert.equal(await source.inputValue(), "authors");
  await query.fill("无请求");
  await source.selectOption("wikipedia");
  await page.waitForTimeout(450);
  assert.equal(calls.length, 0);
  assert.equal(images, 0);
  await query.fill("旧姓名");
  await button("搜索").click();
  await dialog.getByText(/正在查找维基百科/).waitFor();
  await query.fill(title);
  await source.selectOption("authors");
  await button("搜索").click();
  await dialog.getByText("图片不可用").waitFor();
  await button("选用云舟的头像").waitFor();
  assert.equal(await button("选用云舟的头像").count(), 1);
  assert.equal(
    await dialog.getByRole("link", { name: "图片许可" }).getAttribute("rel"),
    "noopener noreferrer",
  );
  await check("多来源查找、加载中和失效图片", [320, 390, 1024]);
  slow.resolve();
  firstPage.resolve();
  await dialog.getByText(/来源响应超时/).waitFor();
  assert.equal(await dialog.getByText("过期的结果").count(), 0);
  const firstSearch = calls.length;
  recoverSource = true;
  await button("重试纵横中文网搜索").click();
  await button("搜索").waitFor();
  assert.equal(calls.length, firstSearch + 1);
  assert.deepEqual(calls.at(-1), { source: "zongheng", query: title });
  assert.equal(await dialog.getByText(/来源响应超时/).count(), 0);
  assert.equal(await button("选用云舟的头像").count(), 1);
  await button("选用云舟的头像").click();
  await dialog.locator("canvas").waitFor();
  assert.equal(writes, 0);
  await button("取消").click();
  await dialog.waitFor({ state: "detached" });
  assert.equal(writes, 0);
  assert.deepEqual(
    calls
      .slice(1, firstSearch)
      .map((i) => i.source)
      .sort(),
    [
      "17k",
      "baike",
      "bangumi",
      "heiyan",
      "kujiang",
      "openlibrary",
      "qidian",
      "qimao",
      "tadu",
      "wikipedia",
      "yuewen",
      "zongheng",
    ],
  );
  await edit("作者").click();
  await button("找头像").click();
  await source.selectOption("openlibrary");
  await button("搜索").click();
  await dialog.getByText(/但图片都不可用/).waitFor();
  assert.equal(await dialog.locator(".avatar-ready").count(), 0);
  assert.equal(await button("选用云舟的头像").count(), 0);
  recoverImage = true;
  const beforeRetry = calls.length;
  await button("重试加载Open Library的云舟头像").click();
  await dialog.getByText("有 1 张可选头像，请核对人物和使用许可。").waitFor();
  assert.equal(await button("选用云舟的头像").count(), 1);
  assert.equal(calls.length, beforeRetry);
  assert.equal(writes, 0);
  await query.fill("空白占位");
  await button("搜索").click();
  await dialog.getByText(/但图片都不可用/).waitFor();
  assert.equal(await button("选用云舟的头像").count(), 0);
  await check("候选全失效和透明占位图", [320, 390]);
  await query.fill("https://user.17k.com/see/www/?userId=41&track=discard");
  assert.equal(await source.inputValue(), "17k");
  assert.equal(calls.length, beforeRetry + 1);
  await button("搜索").click();
  await dialog.getByText(/未找到匹配的头像/).waitFor();
  assert.deepEqual(calls.at(-1), { source: "17k", query: "https://user.17k.com/see/h5/41.html" });
  for (const [provider, url] of [
    ["qingting", "https://m.qtfm.cn/podcasters/12345678901234567890123456789012/"],
    ["weibo", "https://weibo.com/u/42"],
    ["qidian", "https://m.qidian.com/author/42/"],
    ["qidian", "https://www.qidian.com/book/42/"],
    ["qidian", "https://book.qidian.com/info/42/"],
    ["qidian", "https://book.qq.com/book-writer/42"],
    ["qidian", "https://www.xxsy.net/book/42"],
    ["qidian", "https://www.xxsy.net/authorcenter/42.html"],
    ["heiyan", "https://www.heiyan.com/book/42"],
    ["kujiang", "https://m.kujiang.com/book/42"],
    ["qimao", "https://www.qimao.com/zuozhe/Sea_14/"],
  ]) {
    await query.fill(url + "?share=discard");
    assert.equal(await source.inputValue(), provider);
    await button("搜索").click();
    await dialog.getByText(/未找到匹配的头像/).waitFor();
    assert.deepEqual(calls.at(-1), { source: provider, query: url });
  }
  await source.selectOption("qidian");
  await query.fill("作者没有头像");
  await button("搜索").click();
  await dialog.getByText(/找到《湖畔春秋》的作者资料，暂无可用头像/).waitFor();
  assert.equal(await dialog.locator(".avatar-match").count(), 0);
  await query.fill("按作品核对");
  await button("搜索").click();
  await dialog.getByText("书名匹配", { exact: true }).waitFor();
  await dialog.getByText("《湖畔春秋》", { exact: true }).waitFor();
  assert.equal(await dialog.getByText(/暂无可用头像/).count(), 0);
  assert.deepEqual(calls.at(-1), { source: "qidian", query: "按作品核对" });
  await source.selectOption("authors");
  await query.fill("对照两图");
  await button("搜索").click();
  await dialog.getByText(/有 2 张可选头像，其中 1 张书名匹配/).waitFor();
  await dialog.getByText("词条配图，可能是封面").waitFor();
  const byWork = dialog.locator(".avatar-match[data-work-match]");
  assert.equal(await byWork.count(), 1);
  await byWork.getByText("七猫中文网").waitFor();
  await check("词条配图提示与同名作品核对", [320, 390, 768]);
  await query.fill("https://bgm.tv/person/123?ref=discard");
  assert.equal(await source.inputValue(), "bangumi");
  assert.equal(previews, 0);
  await button("搜索").click();
  await dialog.getByText("有 1 张可选头像，请核对人物和使用许可。").waitFor();
  assert.equal(previews, 1);
  assert.equal(
    await dialog.locator(".avatar-photo img").evaluate((img) => getComputedStyle(img).objectPosition),
    "50% 10%",
  );
  await button("裁剪Bangumi的云舟头像").click();
  await dialog.locator("canvas").waitFor();
  // The purple upper half of our 220 x 340 fixture extends past the
  // midpoint of the initial crop, just as in the candidate thumbnail.
  assert(
    await dialog.locator("canvas").evaluate((canvas) => {
      const [r, , b] = canvas.getContext("2d").getImageData(48, 155, 1, 1).data;
      return b > r;
    }),
  );
  const zoom = dialog.getByRole("slider", { name: "缩放头像" });
  await zoom.press("Home");
  assert(Number(await zoom.inputValue()) < 1);
  await button("找头像").click();
  await query.fill("比较头像");
  await button("搜索").click();
  await dialog.getByText(/有 3 张可选头像/).waitFor();
  await check("竖版照片缩放和候选头像卡片", [320, 390, 768]);
  const screen = page.viewportSize();
  for (const width of [320, 390, 768]) {
    await page.setViewportSize({ width, height: 844 });
    const cards = await dialog
      .locator(".avatar-match")
      .evaluateAll((els) =>
        els.map((el) => [el.offsetTop, el.querySelector("img").clientWidth, el.scrollWidth - el.clientWidth]),
      );
    assert.equal(cards.length, 3);
    assert.equal(cards[0][0], cards[1][0]);
    assert.equal(cards[2][0] === cards[0][0], width >= 640);
    assert(cards.every(([, size, extra]) => size >= 72 && extra <= 1));
  }
  await page.setViewportSize(screen);
  await source.selectOption("baike");
  await query.fill("暂停访问");
  await button("搜索").click();
  await dialog.getByText(/来源需要验证/).waitFor();
  assert.equal(await button("重试快懂百科搜索").count(), 0);
  await query.fill("备用预览");
  const beforeFallback = calls.length;
  await button("搜索").click();
  await dialog.getByText("有 1 张可选头像，请核对人物和使用许可。").waitFor();
  assert.equal(calls.length, beforeFallback + 1);
  assert.equal(previews, 2);
  for (const key of ["zongheng", "ximalaya", "qidian", "kujiang", "qimao"]) {
    await source.selectOption(key);
    await query.fill("备用预览");
    await button("搜索").click();
    await dialog.getByText("有 1 张可选头像，请核对人物和使用许可。").waitFor();
    assert.equal(await dialog.getByText("图片不可用").count(), 0);
  }
  assert.equal(previews, 7);
  assert.equal(calls.length, beforeFallback + 6);
  assert.equal(await dialog.getByText("图片不可用").count(), 0);
  await close();
  assert.equal(writes, 0);
  const before = calls.length;
  await go("reader/entities/narrators");
  await edit("演播者").click();
  await button("找头像").click();
  assert.equal(await source.inputValue(), "narrators");
  await query.fill("https://private.invalid/path?something=1");
  await button("搜索").click();
  await dialog.getByRole("alert").waitFor();
  assert.equal(calls.length, before);
  await query.fill(title);
  await button("搜索").click();
  await button("继续查下一页").click();
  await button("选用云舟的头像").waitFor();
  assert.deepEqual(calls.at(-1), { source: "ximalaya", query: title, page: 2 });
  await dialog.getByText("喜马拉雅已查 2 页热门专辑，匹配 1 位主播").waitFor();
  assert.deepEqual(
    calls
      .slice(before, before + 3)
      .map((r) => r.source)
      .sort(),
    ["baike", "bangumi", "ximalaya"],
  );
  await source.selectOption("fanqie");
  await query.fill("分享专辑 https://www.ximalaya.com/album/1234?tracking=private#extra");
  assert.equal(await source.inputValue(), "ximalaya");
  assert.equal(calls.length, before + 4);
  await button("搜索").click();
  await dialog.getByText("专辑所属主播").waitFor();
  assert.deepEqual(calls.at(-1), { source: "ximalaya", query: "https://www.ximalaya.com/album/1234" });
  await check("喜马拉雅主播候选", [320, 390, 1024]);
  await button("选用云舟的头像").click();
  await dialog.locator("canvas").waitFor();
  await button("找头像").click();
  assert.equal(await button("保存头像").count(), 0);
  await button("上传图片").click();
  await button("保存头像").click();
  await dialog.waitFor({ state: "detached" });
  await page.locator(".index-edit img").waitFor();
  assert.equal(writes, 1);
  const adminReads = reads;
  state.admin = false;
  await page.reload();
  await page.locator(".index-link img").waitFor();
  assert.equal(await page.locator(".index-edit").count(), 0);
  assert.equal(reads, adminReads);
  assert.equal(calls.length, before + 5);
  assert(images >= 3);
  state.admin = true;
  await page.reload();
  for (const entry of pattern) await page.unroute(entry);
  console.log("✓ 头像搜索开关、手动触发、错误反馈、过期结果、链接、分页与确认保存");
}
