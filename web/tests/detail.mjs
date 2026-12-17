import assert from "node:assert/strict";
import { waitForLayout } from "./browser.mjs";

/** Synthetic artwork and versioned progress, never a real reader's media. */
export async function testBookDetail({ page, go, button, check, id, book }) {
  const pattern = "**/api/v1/**";
  const entry = "/api/v1/items/" + id(6010);
  const title = "渡口";
  const synopsis = [
    '<p class="source" style="color:red" onclick="void 0">　　<strong>《渡口》</strong>是一部旅行随笔。</p>',
    "<h3>沿途风景</h3>",
    "<p>山间 &amp; 溪流<br>清晨的<em>渡船</em></p>",
    "<blockquote>云散了，天亮了。</blockquote>",
    "<ul><li>山路</li><li>小溪</li></ul>",
    '<p><a href="https://example.org/book">作品主页</a> · <a href="javascript:void(0)">作者</a></p>',
    '<script>隐藏脚本</script><style>隐藏样式</style><img src="/unexpected-cover.png">',
    '<iframe src="/unexpected-frame"></iframe><svg><text>隐藏图形</text></svg>',
  ].join("\n");
  const cover = "/api/v1/media/" + id(5) + "/covers/" + id(6014);
  const widths = [320, 390, 1024];
  let shape = "portrait";
  let sameVersion = true;
  let progressUnavailable = true;
  const pendingFeedback = Promise.withResolvers();
  let submissions = 0;
  const item = {
    ...book,
    item_id: id(6010),
    title,
    description: synopsis,
    authors: [{ id: id(6011), name: "丁遥" }],
    narrators: [{ id: id(6012), name: "季风" }],
    cover: { url: cover },
    permissions: { ...book.permissions, edit: true, publish: true },
    bibliography: { publisher: "远方出版社" },
  };
  const operation = "/api/v1/operations/items/" + item.item_id;
  const covers = [];
  let requests = 0;
  let publication = "published";
  const job = {
    job_id: id(6015),
    library_id: item.library_id,
    type: "scan",
    state: "succeeded",
    submitted_at: "2026-03-01T04:05:06Z",
    progress: { processed: 1, total: 1, unit: "files" },
    scan_counts: { enumerated: 1, cache_hits: 1, probe_calls: 0, catalog_writes: 0 },
    attempt_count: 1,
    max_attempts: 3,
  };
  async function handle(route) {
    const url = new URL(route.request().url());
    const path = url.pathname;
    const respond = (json) => route.fulfill({ json });
    if (path === "/api/v1/me/feedback" && route.request().method() === "POST") {
      const feedback = route.request().postDataJSON();
      assert.equal(feedback.message, "第三章的章节标题有误");
      assert.equal(feedback.item_id, item.item_id);
      if (++submissions === 1) {
        await pendingFeedback.promise;
        return route.fulfill({ status: 503, json: { code: "SERVICE_UNAVAILABLE" } });
      }
      return respond({ ...feedback, feedback_id: id(6016) });
    }
    if (path === entry) {
      assert.equal(publication, "published", "隐藏时不应重新请求读者详情");
      return respond(item);
    }
    if (path === operation) {
      assert.equal(url.searchParams.get("include_audio"), "true");
      if (!requests++) return route.fulfill({ status: 503, json: { code: "SERVICE_UNAVAILABLE" } });
      return respond({
        ...item,
        can_edit: true,
        can_publish: true,
        can_manage: true,
        fields: { title: item.title },
        overrides: {},
        status: publication,
        publication,
        health: "available",
        has_audio: true,
        media_verified: true,
        scan_state: "available",
        source_reachability: "online",
        scan_coverage: "complete",
      });
    }
    if (path === entry + "/metadata") {
      const { fields, expected_revision } = route.request().postDataJSON();
      assert.equal(expected_revision, item.revision);
      item.title = fields.title;
      item.revision++;
      return respond(item);
    }
    if (path === entry + "/publication") {
      const { action, revision } = route.request().postDataJSON();
      assert.equal(revision, item.revision);
      publication = action === "hide" ? "hidden" : "published";
      return respond({ publication, revision: ++item.revision });
    }
    if (path === operation + "/retry" || path === "/api/v1/jobs/" + job.job_id) return respond(job);
    if (path === entry + "/progress" && progressUnavailable)
      return route.fulfill({ status: 503, json: { code: "SERVICE_UNAVAILABLE" } });
    if (path === entry + "/progress")
      return respond({
        position: {
          media_version_id: sameVersion ? item.timeline.media_version_id : id(6013),
          book_ms: 953000,
          track_ms: 953000,
          track_id: id(10),
        },
        revision: 9,
      });
    if (path === entry + "/completion") return respond({ completed: false, revision: 0 });
    if ([cover, cover + "/360", cover + "/480"].includes(path)) {
      covers.push(path);
      if (shape === "missing") return route.fulfill({ status: 404 });
      const w = shape === "portrait" ? 420 : shape === "square" ? 600 : 1000;
      const color = { portrait: "#1e4d45", square: "#3a617e", wide: "#6d5b7e" }[shape];
      return route.fulfill({
        contentType: "image/svg+xml",
        body:
          '<svg xmlns="http://www.w3.org/2000/svg" width="' +
          w +
          '" height="600"><rect width="100%" height="100%" fill="' + color + '"/></svg>',
      });
    }
    return route.fallback();
  }
  await page.route(pattern, handle);
  try {
    await page.setViewportSize({ width: 320, height: 568 });
    await go("reader/book/" + item.item_id);
    await page.getByRole("heading", { name: title, exact: true }).waitFor();
    await page
      .locator('.book-art[data-shape="portrait"] img')
      .last()
      .evaluate((i) => i.decode());
    await button("重试读取进度").waitFor();
    await waitForLayout(page);
    // The book, its controls and the dock must follow the same theme as home.
    // Switch in place so this also covers a system change while reading.
    async function palette(scheme) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.waitForFunction((value) => document.documentElement.dataset.theme === value, scheme);
      await waitForLayout(page);
      const colors = await page.evaluate(() => {
        const style = (selector) => getComputedStyle(document.querySelector(selector));
        return {
          scheme: style(".detail-page").colorScheme,
          canvas: style(".reader-shell").backgroundColor,
          title: style(".detail-title").color,
          text: style(".synopsis").color,
          play: style(".detail-play").backgroundColor,
          selected: style('.detail-tabs [aria-selected="true"]').backgroundColor,
          dock: style(".liquid-dock-shell").getPropertyValue("--prism-ink"),
        };
      });
      assert.equal(colors.scheme, scheme);
      return colors;
    }
    const light = await palette("light");
    await page.locator('.book-art[data-tone="pine"]').waitFor();
    await check("浅色详情与播放操作", widths);
    const dark = await palette("dark");
    assert.equal(await page.locator(".book-art").getAttribute("data-tone"), "pine");
    for (const key of Object.keys(light)) assert.notEqual(light[key], dark[key], key);
    await page.setViewportSize({ width: 320, height: 568 });
    await waitForLayout(page);
    const intro = page.locator(".detail-description");
    const prose = intro.locator(".synopsis");
    const collapsed = await prose.evaluate((node) => node.clientHeight);
    assert.equal(await prose.getByRole("link").count(), 0, "折叠部分不应留下隐藏的键盘焦点");
    await button("展开全文").click();
    assert.equal(await button("收起简介").getAttribute("aria-expanded"), "true");
    assert((await prose.evaluate((node) => node.clientHeight)) > collapsed);
    assert.equal(await prose.locator("p strong").innerText(), "《渡口》");
    assert.equal(await prose.locator("h3").innerText(), "沿途风景");
    assert.match(await prose.innerText(), /山间 & 溪流\n清晨的渡船/);
    assert.equal(await prose.locator("em").innerText(), "渡船");
    assert.equal(await prose.locator("blockquote").innerText(), "云散了，天亮了。");
    assert.deepEqual(await prose.locator("li").allTextContents(), ["山路", "小溪"]);
    assert.equal(await prose.locator("script,style,img,iframe,svg,[style],[onclick],.source").count(), 0);
    assert.doesNotMatch(await prose.innerText(), /隐藏|<p>|&amp;/);
    const link = prose.getByRole("link");
    assert.equal(await link.getAttribute("href"), "https://example.org/book");
    assert.equal(await link.getAttribute("rel"), "noopener noreferrer");
    assert.match(await prose.innerText(), /作者/);
    await check("简介排版、换行、引用、列表和链接", widths);
    await button("收起简介").click();
    await page.setViewportSize({ width: 320, height: 568 });
    await button("展开全文").waitFor();
    assert.equal(await page.locator(".detail-credits .detail-expand").count(), 0, "短书名和署名无需收起");
    const creditsFit = await page.evaluate(() => {
      if (!matchMedia("(pointer: coarse)").matches) return true;
      const { style } = document.documentElement;
      const previous = style.fontSize;
      const names = document.querySelectorAll(".detail-credits a");
      try {
        return (
          names.length === 2 &&
          [80, 100, 150].every((size) => {
            style.fontSize = size + "%";
            return Array.from(names).every((a) => a.offsetHeight >= 44 && a.offsetWidth >= 44);
          })
        );
      } finally {
        style.fontSize = previous;
      }
    });
    assert(creditsFit, "窄屏作者和演播者链接应保留 44 像素触控区域");
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(await button("开始收听").count(), 0);
    assert(await button("播放本书").isEnabled());
    progressUnavailable = false;
    await button("重试读取进度").click();
    await page.getByRole("button", { name: /继续收听/ }).waitFor();
    assert(covers.length > 0 && !covers.includes(cover), "打开详情不应下载原始封面");
    await button("查看完整封面").click();
    const viewer = page.getByRole("dialog", { name: "书目封面" });
    await viewer.getByRole("img").evaluate((img) => img.decode());
    assert.equal(covers.filter((path) => path === cover).length, 1, "放大时只下载一次原图");
    await button("关闭封面").click();
    await button("更多操作").click();
    const more = page.getByRole("dialog", { name: "更多操作" });
    await more.getByRole("button", { name: "加入队列" }).waitFor();
    await more.getByRole("button", { name: "加入书单" }).waitFor();
    assert.equal(await more.getByText("复制链接").count(), 0);
    await more.getByRole("button", { name: "反馈", exact: true }).click();
    const feedback = page.getByRole("dialog", { name: "书目反馈" });
    const description = feedback.getByRole("textbox", { name: "详细说明" });
    await description.fill("第三章的章节标题有误");
    await button("提交反馈").click();
    await feedback.locator('[aria-busy="true"]').waitFor();
    assert(!(await description.isEditable()));
    assert(await feedback.getByRole("combobox").isDisabled());
    pendingFeedback.resolve();
    await feedback.getByRole("alert").waitFor();
    assert.equal(await description.inputValue(), "第三章的章节标题有误");
    assert(await description.isEditable());
    await button("提交反馈").click();
    await feedback.waitFor({ state: "detached" });
    assert.equal(submissions, 2);
    console.log("✓ 进度读取失败可单独重试，反馈提交期间保护输入，失败后保留内容");
    await button("更多操作").click();
    await more.getByRole("button", { name: "编辑书目元数据" }).click();
    const edit = page.getByRole("dialog", { name: "编辑书目元数据" });
    assert.equal(await edit.getByRole("textbox", { name: "书名", exact: true }).inputValue(), title);
    assert.equal(await edit.getByRole("textbox", { name: "简介", exact: true }).inputValue(), synopsis);
    await edit.getByRole("button", { name: "关闭弹窗" }).click();
    await page.getByRole("tab", { name: "章节" }).click();
    await page.locator('.chapter[aria-current="true"]').filter({ hasText: "旅程 954" }).waitFor();
    assert.equal(await page.getByLabel("跳到章节组").inputValue(), "23");
    await button("切换至倒序").click();
    assert.equal(await page.locator(".chapter-no").first().innerText(), "1000");
    await page.getByLabel("查找章节").fill("32");
    assert.equal(await page.locator(".chapter-no").innerText(), "32");
    const original = page.url();
    const manager = page.getByRole("dialog", { name: "管理此书目" });
    await button("更多操作").click();
    assert.equal(requests, 0, "查看详情、更多操作和元数据编辑都不应请求管理接口");
    await button("管理此书目").click();
    await manager.getByRole("button", { name: "重试" }).click();
    await button("隐藏书目").waitFor();
    assert.equal(page.url(), original);
    await check("书目管理面板和发布操作", widths);
    await button("书目信息").click();
    const field = manager.getByRole("textbox", { name: "书名", exact: true });
    await field.fill("渡口新编");
    await manager.getByRole("button", { name: "关闭弹窗" }).click();
    await page.getByRole("dialog", { name: "放弃未保存的修改" }).getByText("取消").click();
    assert.equal(await field.inputValue(), "渡口新编");
    await button("保存书目信息").click();
    await manager.getByText(/^渡口新编 ·/).waitFor();
    await manager.getByRole("button", { name: "关闭弹窗" }).click();
    await page.getByRole("heading", { name: "渡口新编", exact: true }).waitFor();
    assert.equal(page.url(), original);
    assert.equal(await page.getByLabel("查找章节").inputValue(), "32");
    assert.equal(await page.locator(".chapter-no").innerText(), "32");
    await button("切换至正序").click();
    await button("回到当前章节").click();
    const active = page.locator('.chapter[aria-current="true"]');
    await active.waitFor();
    assert(
      await active.evaluate((n) => {
        const list = n.closest("ol").getBoundingClientRect(),
          row = n.getBoundingClientRect();
        return row.top >= list.top - 1 && row.bottom <= list.bottom + 1;
      }),
      "恢复章节时应同时把当前章节滚入目录",
    );
    await page.getByRole("tab", { name: "详情" }).click();
    await button("展开全文").click();
    await button("收起简介").click();
    await page.evaluate(() => window.scrollTo(0, 0));
    await check("详情页封面、元数据操作与续听定位", widths);
    await button("更多操作").click();
    await button("管理此书目").click();
    await button("重新核验媒体").click();
    const progress = page.getByRole("dialog", { name: "书库扫描" });
    await progress.getByText("已完成", { exact: true }).waitFor();
    assert.equal(await progress.getByRole("link").count(), 0);
    await progress.getByRole("button", { name: "关闭弹窗" }).click();
    await button("隐藏书目").click();
    await button("恢复发布").waitFor();
    await manager.getByRole("button", { name: "关闭弹窗" }).click();
    await page.getByText("书目已隐藏", { exact: true }).waitFor();
    await button("管理此书目").click();
    await button("恢复发布").click();
    await button("隐藏书目").waitFor();
    await manager.getByRole("button", { name: "关闭弹窗" }).click();
    await page.getByRole("heading", { name: "渡口新编", exact: true }).waitFor();
    assert.equal(page.url(), original);
    console.log("✓ 任务进度、隐藏和恢复发布均留在书详情");
    sameVersion = false;
    for (shape of ["square", "wide", "missing"]) {
      await page.reload();
      if (shape === "missing") await page.locator(".book-standin .book-jacket").waitFor();
      else {
        const tone = shape === "square" ? "fjord" : "iris";
        await page.locator(`.book-art[data-shape="${shape}"][data-tone="${tone}"]`).waitFor();
      }
      await button("开始收听").waitFor();
      await page.getByRole("tab", { name: "章节" }).click();
      assert.equal(await page.locator('.chapter[aria-current="true"]').count(), 0);
      assert.equal(await page.getByLabel("跳到章节组").inputValue(), "0");
    }
    console.log("✓ 方封面、横封面、缺图回退和旧版本进度隔离");
  } finally {
    pendingFeedback.resolve();
    await page.unroute(pattern, handle);
  }
}
