import assert from "node:assert/strict";
import { waitForLayout } from "./browser.mjs";

async function holdRequest(page, path) {
  const release = Promise.withResolvers();
  await page.route(
    path,
    async (route) => {
      await release.promise;
      await route.continue();
    },
    { times: 1 },
  );
  return { sent: page.waitForRequest(path), release: release.resolve };
}

// The player is paused on a known position. Opening or dismissing a tool must
// neither seek nor collapse the entire player, even with animations enabled.
export async function testPlayerSheets(page) {
  const player = page.locator("dialog.player-dialog");
  const sheet = player.locator(".player-sheet");
  const tools = player.locator(".player-tools button");
  const bar = player.getByLabel("播放进度");
  const before = await bar.inputValue();
  const expectClosed = async (index) => {
    await sheet.waitFor({ state: "detached" });
    assert(await tools.nth(index).evaluate((el) => document.activeElement === el));
    assert.equal(await bar.inputValue(), before);
  };
  const pull = async (distance) => {
    const box = await sheet.locator(".player-sheet-grip").boundingBox();
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x, y + distance, { steps: 4 });
    const moved = await sheet.locator(".player-sheet-grip").boundingBox();
    assert(Math.abs(moved.y - box.y - distance) < 2);
    await page.mouse.up();
  };
  await page.emulateMedia({ reducedMotion: "no-preference" });
  try {
    for (let index = 0; index < 5; index++) {
      await tools.nth(index).click();
      await sheet.waitFor();
      await sheet.evaluate((el) => Promise.all(el.getAnimations().map((animation) => animation.finished)));
      assert(await sheet.evaluate((el) => el.contains(document.activeElement)));
      assert(await player.locator(".player-panel").evaluate((el) => el.inert));
      assert(await player.locator(".player-art").isVisible());
      const box = await sheet.boundingBox();
      assert(Math.abs(box.y + box.height - page.viewportSize().height) < 1);
      if (index === 0) {
        await pull(15);
        await page.waitForFunction(() => !document.querySelector(".player-sheet")?.style.transform);
        await pull(165);
      } else if (index === 1) {
        await page.mouse.click(20, 30);
      } else if (index === 2) {
        await sheet.getByRole("button", { name: "自定义" }).click();
        await page.keyboard.press("Escape");
        await sheet.getByRole("button", { name: "自定义" }).waitFor();
        await page.keyboard.press("Escape");
      } else {
        await sheet.getByRole("button", { name: /^关闭/ }).click();
      }
      await expectClosed(index);
    }
  } finally {
    await page.emulateMedia({ reducedMotion: "reduce" });
  }
  console.log("✓ 五个工具从底部打开，短拖回弹、下拉收起、遮罩、关闭键和 Esc 均不影响播放进度");

  // A save may complete after the reader has dismissed the form.
  await tools.nth(3).click();
  await sheet.getByText("过往片段", { exact: true }).waitFor();
  const save = await holdRequest(page, "**/api/v1/items/*/bookmarks");
  try {
    await sheet.getByRole("button", { name: "保存书签" }).click();
    await save.sent;
    await page.keyboard.press("Escape");
    await expectClosed(3);
    await tools.nth(4).click();
  } finally {
    save.release();
  }
  await player.getByText(/书签已保存至/).waitFor();
  await sheet.getByRole("button", { name: "关闭更多选项" }).click();
  await expectClosed(4);
  console.log("✓ 书签保存回执不会关闭随后打开的面板");
}

export async function testPlayerDirectory(page, url) {
  await page.goto(url);
  await page.getByRole("button", { name: "从 0:01 收听" }).click();
  const player = page.locator("dialog.player-dialog");
  const button = (name) => player.getByRole("button", { name, exact: true });
  await button("暂停").click();
  await button("播放").waitFor();
  await button("1×").click();
  await button("1.5×").click();
  const sheet = player.getByRole("dialog", { name: "章节目录" });
  const list = sheet.getByRole("list");
  const search = sheet.getByRole("searchbox");
  const pager = sheet.getByLabel("跳到章节组");
  const header = sheet.locator(".player-option-title");
  const open = async () => {
    await button("目录").click();
    await sheet.evaluate((el) => Promise.all(el.getAnimations().map((animation) => animation.finished)));
  };
  const expectPlayback = async (title) => {
    await sheet.waitFor({ state: "detached" });
    await player.locator(".playing-byline").filter({ hasText: title }).waitFor();
    // A changed title alone can still mean a paused seek at 0:00.
    await button("暂停").waitFor();
    await page.waitForFunction(
      () => Number(document.querySelector('dialog input[aria-label="播放进度"]').value) > 250,
    );
    await button("暂停").click();
    await button("播放").waitFor();
    await button("1.5×").waitFor();
    assert((await player.locator(".playing-byline").innerText()).includes(title));
  };
  const assertRowVisible = async (target = list.locator("[aria-current]")) => {
    await waitForLayout(page);
    const bounds = await list.boundingBox();
    const row = await target.boundingBox();
    assert(row.y >= bounds.y - 1 && row.y + row.height <= bounds.y + bounds.height + 1, "章节被遮挡");
  };
  await open();
  assert.equal(await list.getByRole("button").count(), 40);
  const end = list.getByRole("button", { name: /第 40 章.*时长/ });
  assert.equal(await end.count(), 1);
  const fixed = await header.boundingBox();
  const assertPinned = async () => {
    const overflow = await sheet.evaluate((el) =>
      [el, el.querySelector(".player-chapters"), el.querySelector(".chapters")].map((node) => ({
        extra: node.scrollHeight - node.clientHeight,
        offset: node.scrollTop,
      })),
    );
    for (const { extra, offset } of overflow) {
      assert(extra <= 1, "章节列表外意外多出 " + extra + "px 可滚动区域");
      assert.equal(offset, 0, "目录外框发生滚动");
    }
    assert(Math.abs((await header.boundingBox()).y - fixed.y) < 1);
    for (const el of [search, pager, button("关闭章节目录")]) {
      assert(
        await el.evaluate((node) => {
          const rect = node.getBoundingClientRect();
          return node.contains(
            document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2),
          );
        }),
        "搜索、翻页和关闭必须保持可操作",
      );
    }
  };

  // A second swipe at the end of a long list used to scroll the entire
  // sheet past the final row, taking search and pagination off the screen.
  await list.evaluate((el) => (el.scrollTop = el.scrollHeight));
  const box = await list.boundingBox();
  if (page.context().browser().browserType().name() === "chromium") {
    const cdp = await page.context().newCDPSession(page);
    const touch = (type, fraction) =>
      cdp.send("Input.dispatchTouchEvent", {
        type,
        touchPoints: fraction == null ? [] : [{ x: box.x + box.width / 2, y: box.y + box.height * fraction }],
      });
    try {
      await touch("touchStart", 0.85);
      for (let i = 1; i <= 7; i++) await touch("touchMove", 0.85 - i / 10);
      await touch("touchEnd");
    } finally {
      await cdp.detach();
    }
  } else {
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.wheel(0, 500);
  }
  await waitForLayout(page);
  await assertPinned();
  const last = await end.boundingBox();
  assert(Math.abs(last.y + last.height - box.y - box.height) <= 1, "第 40 章下方不能出现空白滚动区");
  await button("回到当前章节").click();
  await assertRowVisible();
  await list.evaluate((el) => (el.scrollTop = el.scrollHeight));
  await search.fill("第");
  assert.equal(await list.evaluate((el) => el.scrollTop), 0, "新搜索应从第一条结果开始");
  // Some mobile keyboards shrink the whole page in landscape.
  const screen = page.viewportSize();
  await page.setViewportSize({ width: 568, height: 158 });
  await assertRowVisible(list.getByRole("button").first());
  await pager.selectOption("1");
  await assertRowVisible(list.getByRole("button", { name: /第 41 章.*时长/ }));
  await page.setViewportSize(screen);
  await search.press("Escape");
  await waitForLayout(page);
  await assertPinned();
  await button("下一组章节").click();
  assert.equal(await pager.inputValue(), "1");
  assert.equal(await list.evaluate((el) => el.scrollTop), 0);
  await list.evaluate((el) => (el.scrollTop = el.scrollHeight));
  await assertPinned();
  await button("下一组章节").click();
  assert.equal(await list.getByRole("button").count(), 1);
  await button("上一组章节").click();
  await search.fill("40");
  await end.locator(".chapter-play").tap();
  await expectPlayback("第 40 章");
  await open();
  // A taller list clamps scrollTop at the bottom. Rotating back must keep
  // the current chapter visible without switching to manual browsing.
  for (const [width, height] of [
    [768, 1024],
    [653, 280],
    [360, 665],
  ]) {
    await page.setViewportSize({ width, height });
    await assertRowVisible();
    assert.equal(await button("回到当前章节").count(), 0);
  }
  // Rotate immediately after scrolling away, before the next paint.
  await list.evaluate((el) => (el.scrollTop = 0));
  await page.setViewportSize({ width: 844, height: 390 });
  await assertRowVisible(list.getByRole("button").first());
  await button("回到当前章节").click();
  await assertRowVisible();
  await page.setViewportSize(screen);
  await assertRowVisible();
  await assertPinned();
  await search.fill("41");
  await list.getByRole("button", { name: /第 41 章.*时长/ }).click();
  await expectPlayback("第 41 章");
  console.log("✓ 目录滑到底继续上划只有列表可滚动，暂停后点搜索结果的图标或章节行，同轨和跨轨均自动播放");

  // A later bookmark seek must not inherit a pending chapter's play intent.
  await open();
  await search.fill("1");
  const selection = await holdRequest(page, "**/api/v1/playback/sessions/*/playback");
  try {
    await list.getByRole("button").press("Enter");
    await selection.sent;
    await sheet.waitFor({ state: "detached" });
    await button("书签").click();
    await player.getByRole("button", { name: /过往片段/ }).click();
  } finally {
    selection.release();
  }
  await player.locator(".playing-byline").filter({ hasText: "第 40 章" }).waitFor();
  await button("播放").waitFor();
  await button("结束播放").click();
  console.log("✓ 选章未确认时改跳书签，迟到的选章响应不会启动播放");
}
