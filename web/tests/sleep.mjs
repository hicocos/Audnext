import assert from "node:assert/strict";
import { waitForLayout } from "./browser.mjs";

async function testSwipe(page, pane) {
  const slider = pane.getByRole("slider", { name: "分钟刻度" });
  const input = pane.getByLabel("自定义分钟数");
  const progress = pane.getByLabel("播放进度");
  const before = await progress.inputValue();
  const cdp =
    page.context().browser().browserType().name() === "chromium"
      ? await page.context().newCDPSession(page)
      : null;
  // Use browser touch input to exercise gesture arbitration with the panel and
  // media controls. The same gesture is available with a mouse on the desktop.
  const drag = async (target, offsets, cancel = false) => {
    const rect = await target.boundingBox();
    const x = rect.x + rect.width / 2;
    const y = rect.y + rect.height / 2;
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
    for (const [dx, expected] of offsets) {
      if (cdp) await touch("touchMove", dx);
      else await page.mouse.move(x + dx, y, { steps: 3 });
      await page.waitForFunction(
        (n) => document.querySelector(".minute-value input")?.value === String(n),
        expected,
      );
      assert.equal(await slider.getAttribute("aria-valuenow"), String(expected));
      const clock =
        expected >= 60 ? Math.floor(expected / 60) + ":" + String(expected % 60).padStart(2, "0") : expected;
      assert.match(await pane.locator(".minute-picker [type=submit]").innerText(), new RegExp(clock + ":00"));
    }
    if (cdp) await touch(cancel ? "touchCancel" : "touchEnd");
    else await page.mouse.up();
  };
  try {
    await waitForLayout(page);
    await drag(slider, [
      [-32, 32],
      [-80, 35],
      [-48, 33],
    ]);
    await drag(input, [[-32, 35]]);
    assert(!(await input.evaluate((el) => el === document.activeElement)), "拖动数字不应打开键盘");
    if (cdp) {
      await drag(slider, [[64, 31]], true);
      assert.equal(await input.inputValue(), "35", "系统中断手势应还原拖动前的分钟数");
    }
    await input.fill("358");
    await drag(slider, [
      [-96, 360],
      [-64, 358],
    ]);
    await input.fill("2");
    await drag(slider, [
      [80, 1],
      [16, 5],
    ]);
    await input.fill("30");
    await drag(slider, [[-80, 35]]);
    assert.equal(await progress.inputValue(), before, "调整定时不能改变收听进度");
  } finally {
    await cdp?.detach();
  }
}

async function testSleepOptions(page) {
  const pane = page.getByRole("dialog", { name: "播放器" });
  const button = (name) => pane.getByRole("button", { name, exact: true });
  const timer = button("定时");
  await timer.click();
  const on = pane.getByRole("switch");
  assert.equal(await on.getAttribute("aria-checked"), "false");
  await button("自定义").click();
  const slider = pane.getByRole("slider", { name: "分钟刻度" });
  const input = pane.getByLabel("自定义分钟数");
  const apply = pane.locator(".minute-picker [type=submit]");
  await slider.press("Home");
  assert.equal(await input.inputValue(), "1");
  assert(await button("减少 1 分钟").isDisabled());
  await slider.press("End");
  assert.equal(await input.inputValue(), "360");
  assert(await button("增加 1 分钟").isDisabled());
  await slider.press("ArrowLeft");
  assert.equal(await input.inputValue(), "359");
  for (const invalid of ["", "0", "361", "1.5", "3600"]) {
    await input.fill(invalid);
    assert(await apply.isDisabled());
  }
  await input.fill("29");
  await button("增加 1 分钟").click();
  await testSwipe(page, pane);
  // A fast flick must not swallow the very next tap on the confirmation.
  await button("播放 35:00 后暂停").tap();
  await pane.locator(".player-header p").waitFor();
  await timer.click();
  assert.equal(await on.getAttribute("aria-checked"), "true");
  assert.equal(await button("自定义").getAttribute("aria-pressed"), "true");
  await on.click();
  assert.equal(await on.getAttribute("aria-checked"), "false");
  assert.match(await on.innerText(), /上次定时 35 分钟/);
  await on.click();
  await pane.locator(".player-header p").waitFor();
  await timer.click();
  await button("自定义").click();
  assert.equal(await input.inputValue(), "35");
  await slider.press("Escape");
  await button("自定义").waitFor();
  await on.click();
  await button("关闭定时面板").click();
  console.log("✓ 定时刻度跟手变化、反向拖动、键盘、上下限与上次定时开关");
}

// The fixture contains two eight-second audio files with four two-second
// episodes in each file. No timer or playback code in the app is mocked.
export async function testSleepPlayback(page, url, waitForSave) {
  const pane = page.getByRole("dialog", { name: "播放器" });
  const button = (name) => pane.getByRole("button", { name, exact: true });
  const base = Date.now();
  const advance = async (ms) => {
    // Simulate a background tab that was suspended past its deadline.
    await page.clock.setFixedTime(base + ms);
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  };
  const status = pane.locator(".player-header");
  const jump = async (seconds, wait = true) => {
    await button("更多").click();
    await pane.getByText("按全书时间跳转", { exact: true }).click();
    await pane.getByLabel("秒", { exact: true }).fill(String(seconds));
    await button("跳转").click();
    if (!wait) return;
    await waitForSave(seconds * 1000);
    await button("播放").waitFor();
  };
  const hold = async (path) => {
    const release = Promise.withResolvers();
    await page.route(
      path,
      async (route) => {
        await release.promise;
        await route.continue();
      },
      { times: 1 },
    );
    return { started: page.waitForRequest(path), release: release.resolve };
  };
  await page.clock.setFixedTime(base);
  await page.goto(url);
  const opening = await hold("**/api/v1/playback/sessions");
  await page.getByRole("button", { name: "从 0:09 收听" }).click();
  await opening.started;
  await button("定时").click();
  await button("播完2集").click();
  opening.release();
  await button("暂停").click();
  await button("播放").waitFor();
  await status.getByText("播完第 6 集后暂停").waitFor();
  await button("定时").click();
  await pane.getByRole("switch").click();
  await button("关闭定时面板").click();
  await testSleepOptions(page);

  await jump(4);
  await button("1×").click();
  await button("3.0×").click();
  await button("定时").click();
  await button("播完2集").click();
  await status.getByText("播完第 4 集后暂停").waitFor();
  await button("播放").click();
  await status.getByText("本集结束，已暂停").waitFor();
  await waitForSave(8000);
  await button("3×").click();
  await button("1.0×").click();
  await button("定时").click();
  await pane.getByRole("checkbox", { name: "到时播完本集再停" }).click();
  await button("自定义").click();
  await pane.getByLabel("自定义分钟数").fill("1");
  await button("播放 1:00 后播完本集再停").click();
  await jump(10);
  await button("播放").click();
  await button("暂停").waitFor();
  await advance(61000);
  await status.getByText("本集播完后暂停").waitFor();
  await status.getByText("本集结束，已暂停").waitFor();
  await waitForSave(12000);
  console.log("✓ 3 倍速跨集定时在音轨末尾暂停，倒计时后播完跳转到的内嵌章节，进度精确到交界处");

  await button("定时").click();
  await pane.getByRole("switch").click();
  await button("定时").click();
  await advance(91000);
  await pane.getByRole("checkbox").click();
  await button("关闭定时面板").click();
  await button("播放").click();
  await button("暂停").waitFor();
  await advance(122000);
  await status.getByText("睡眠定时已到期").waitFor();
  await button("播放").waitFor();
  assert.equal(await status.locator("p").count(), 0);
  console.log("✓ 更改到时播放选项不重置倒计时，页面恢复时补检到期并暂停");

  await jump(4);
  await button("定时").click();
  await pane.getByRole("switch").click();
  const path = "**/api/v1/playback/sessions/*/playback";
  const seeking = await hold(path);
  await jump(6, false);
  await seeking.started;
  await advance(183000);
  await status.getByText("睡眠定时已到期").waitFor();
  const noBranch = () => !Object.keys(localStorage).some((key) => key.includes(":branch:"));
  await page.waitForFunction(noBranch);
  const reply = page.waitForResponse(path);
  seeking.release();
  await (await reply).finished();
  await button("播放").waitFor();
  await waitForSave(4000);
  await waitForLayout(page);
  assert(await page.evaluate(noBranch), "迟到的播放回执不应重建已清理的本地进度");
  await button("结束播放").click();
  console.log("✓ 加载中设定集数按实际续播位置计算，未确认的跳转在定时到达时不会覆盖已保存位置");
}
