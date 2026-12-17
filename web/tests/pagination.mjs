import assert from "node:assert/strict";
import { waitForLayout } from "./browser.mjs";

export async function testPagination({ page, go, id, check }) {
  const route = "**/api/v1/discovery/entities?**";
  const pager = page.getByRole("navigation", { name: "结果翻页" });
  const button = (name) => pager.getByRole("button", { name, exact: true });
  const visit = (page, total) =>
    pager.getByText(`第 ${page} 页，共 ${total} 页`, { exact: true }).waitFor({ state: "attached" });
  const requests = [];
  const hold = Promise.withResolvers();
  const read = async (request) => {
    const params = new URL(request.request().url()).searchParams;
    assert.equal(params.get("include_total"), "true");
    const cursor = params.get("cursor");
    const q = params.get("q");
    requests.push([params.get("kind"), cursor, q]);
    if (cursor === "removed") {
      return request.fulfill({ json: { items: [], total_pages: 1, next_cursor: null } });
    }
    const current = cursor === "direct" ? 40 : cursor === "last" ? 3 : cursor === "after+/=" ? 2 : 1;
    const total = q ? 1 : cursor === "direct" ? 40 : 3;
    if (cursor === "after+/=") await hold.promise;
    await request.fulfill({
      json: {
        items: [{ name: q || "人物 " + current, entity_id: id(8000 + current), item_count: 4 }],
        current_page: current,
        total_pages: total,
        next_cursor: current === total ? null : current === 1 ? "after+/=" : "last",
      },
    });
  };
  await page.route(route, read);
  try {
    await page.setViewportSize({ width: 390, height: 844 });
    await go("reader/entities/narrators");
    await visit(1, 3);
    assert.deepEqual(requests, [["narrators", null, null]]);
    const first = await pager.locator(".page-pill").boundingBox();
    await button("下一页").click();
    await pager.and(page.locator('[aria-busy=true]')).waitFor();
    assert(await button("上一页").isDisabled() && await button("下一页").isDisabled());
    hold.resolve();
    await visit(2, 3);
    await button("下一页").click();
    await visit(3, 3);
    const last = await pager.locator(".page-pill").boundingBox();
    assert(Math.abs(first.x - last.x) < 1, "首页快捷键不应挪动翻页按钮");
    assert(await button("下一页").isDisabled());
    assert.equal(requests.length, 3);
    await check("带总页数的末页、首页快捷键与窄屏间距", [320, 390, 1024]);
    await button("首页").click();
    await visit(1, 3);
    assert(!page.url().includes("page="));
    await go("reader/entities/series?page=direct");
    await visit(40, 40);
    assert(await button("回到首页").isEnabled());
    await page.setViewportSize({ width: 320, height: 568 });
    const font = await page.evaluate(() => {
      const style = document.documentElement.style;
      const previous = style.fontSize;
      style.fontSize = "150%";
      return previous;
    });
    await waitForLayout(page);
    assert(await pager.evaluate((node) => node.scrollWidth <= node.clientWidth &&
      [...node.querySelectorAll("button")].every((b) => b.clientWidth >= 44 && b.clientHeight >= 44)));
    await page.evaluate((font) => (document.documentElement.style.fontSize = font), font);
    const input = page.getByLabel("搜索系列名称");
    await input.fill("春晓");
    await input.press("Enter");
    await page.getByText("春晓", { exact: true }).first().waitFor();
    assert.deepEqual(requests.at(-1), ["series", null, "春晓"]);
    assert.equal(await pager.count(), 0);
    await go("reader/entities/authors?q=回退&page=removed");
    await page.getByText("回退", { exact: true }).first().waitFor();
    assert.deepEqual(requests.slice(-2), [["authors", "removed", "回退"], ["authors", null, "回退"]]);
    assert(!page.url().includes("page="));
  } finally {
    hold.resolve();
    await page.unroute(route, read);
  }
}
