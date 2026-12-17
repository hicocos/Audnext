import assert from "node:assert/strict";
import { waitForLayout } from "./browser.mjs";

export async function testRatePlayback(page, url) {
  // The audio element is detached from the DOM. Observe the active element
  // across track changes without mocking its clock.
  await page.addInitScript(() => {
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () {
      window.playingMedia = this;
      return play.call(this);
    };
  });
  const pane = page.getByRole("dialog", { name: "播放器" });
  const button = (name) => pane.getByRole("button", { name, exact: true });
  const slider = pane.getByRole("slider", { name: "播放倍速" });
  const scale = slider.locator(".rate-scale");
  const value = slider.locator(".rate-value");
  const bar = pane.getByLabel("播放进度");
  const panel = pane.getByRole("dialog", { name: "播放速度" });
  const check = async (rate) => {
    await page.waitForFunction((r) => window.playingMedia?.playbackRate === r, rate);
    assert.equal(await page.evaluate(() => window.playingMedia.defaultPlaybackRate), rate);
    assert.equal(await pane.locator(".player-tools button").nth(1).innerText(), rate + "×");
  };
  const start = async () => {
    await page.getByRole("button", { name: "从 0:01 收听" }).click();
    await button("暂停").click();
    await button("播放").waitFor();
  };
  await page.goto(url);
  await start();
  const before = await bar.inputValue();
  await button("1×").click();
  await slider.waitFor();
  await waitForLayout(page);
  assert.deepEqual(await panel.locator(".rate-presets button").allTextContents(), [
    "1.0×",
    "1.25×",
    "1.5×",
    "2.0×",
    "3.0×",
  ]);
  const cdp =
    page.context().browser().browserType().name() === "chromium"
      ? await page.context().newCDPSession(page)
      : null;
  const swipe = async (target, steps, cancel = false) => {
    const box = await target.boundingBox();
    const x = box.x + box.width / 2,
      y = box.y + box.height / 2;
    const touch = (type, dx) =>
      cdp.send("Input.dispatchTouchEvent", {
        type,
        touchPoints: dx === undefined ? [] : [{ x: x + dx, y }],
      });
    if (cdp) await touch("touchStart", 0);
    else {
      await page.mouse.move(x, y);
      await page.mouse.down();
    }
    for (const [dx, rate] of steps) {
      if (cdp) await touch("touchMove", dx);
      else await page.mouse.move(x + dx, y);
      await page.waitForFunction(
        (r) => document.querySelector(".rate-slider")?.getAttribute("aria-valuenow") === String(r),
        rate,
      );
      assert.equal(await value.textContent(), (Number.isInteger(rate) ? rate.toFixed(1) : rate) + "×");
      await check(rate);
    }
    if (cdp) await touch(cancel ? "touchCancel" : "touchEnd");
    else await page.mouse.up();
  };
  try {
    await swipe(scale, [
      [-90, 1.25],
      [-36, 1.1],
    ]);
    await swipe(value, [[-54, 1.25]]);
    assert.equal(await panel.getByRole("button", { name: "1.25×" }).getAttribute("aria-pressed"), "true");
    if (cdp) {
      await swipe(scale, [[36, 1.15]], true);
      await check(1.25);
    }
    await slider.press("Home");
    await swipe(scale, [
      [72, 0.5],
      [36, 0.6],
    ]);
    await slider.press("End");
    await swipe(scale, [
      [-72, 3],
      [-36, 2.9],
    ]);
  } finally {
    await cdp?.detach();
  }
  await slider.press("Home");
  await slider.press("PageUp");
  await slider.press("ArrowRight");
  await check(0.8);
  assert.equal(await bar.inputValue(), before, "调速不能跳转进度");
  await slider.press("Escape");
  await panel.waitFor({ state: "detached" });
  assert(await button("0.8×").evaluate((el) => el === document.activeElement));
  await button("0.8×").click();
  await button("2.0×").click();
  await panel.waitFor({ state: "detached" });
  await check(2);
  await button("2×").click();
  const box = await scale.boundingBox();
  await scale.click({ position: { x: box.width / 2 + 54, y: box.height / 2 } });
  await check(2.15);
  await button("关闭倍速面板").click();
  assert.equal(await bar.inputValue(), before);
  console.log("✓ 横滑数字和刻度、反向拖动、手势中断、边界回拖、键盘、点击刻度及五档快捷倍速");

  await button("结束播放").click();
  await pane.waitFor({ state: "detached" });
  await page.reload();
  await start();
  await check(2.15);
  await button("定时").click();
  await button("播完2集").click();
  await button("播放").click();
  await pane.locator(".playing-byline").filter({ hasText: "音轨 2" }).waitFor();
  await page.waitForFunction(
    () => window.playingMedia.currentTime > 0.1 && window.playingMedia.currentTime < 4,
  );
  await check(2.15);
  await button("2.15×").click();
  await button("1.5×").click();
  await check(1.5);
  await pane.locator(".player-header p").filter({ hasText: "播完第 2 集后暂停" }).waitFor();
  await button("重新播放").waitFor();
  assert.equal(await pane.locator(".player-header p").count(), 0);
  await button("结束播放").click();
  console.log("✓ 自定义倍速刷新及跨轨后保持一致，播放中调速保留按集定时");
}
