import assert from "node:assert/strict";

/** Synthetic pointer events don't exercise the browser's touch arbitration.
 * Use real touch input on Chromium and a real pointer on other engines. */
export async function testCleanupSlide(page) {
  await page.setViewportSize({ width: 390, height: 844 });
  const button = (name) => page.getByRole("button", { name, exact: true });
  const requests = [];
  const intercept = async (route) => {
    requests.push(route.request().postDataJSON());
    await route.fulfill({ status: 503, json: { code: "SERVICE_UNAVAILABLE" } });
  };
  await page.route("**/api/v1/jobs", intercept);
  const cdp =
    page.context().browser()?.browserType().name() === "chromium"
      ? await page.context().newCDPSession(page)
      : null;
  try {
    await button("清理播放缓存").click();
    const knob = button("提交清理任务");
    await knob.scrollIntoViewIfNeeded();
    const { x, y, travel, touchAction } = await knob.evaluate((el) => {
      const box = el.getBoundingClientRect();
      return {
        x: box.x + box.width / 2,
        y: box.y + box.height / 2,
        travel: el.parentElement.clientWidth - el.offsetWidth - 2 * el.offsetLeft,
        touchAction: getComputedStyle(el).touchAction,
      };
    });
    assert.equal(touchAction, "none");
    const drag = async (ratio, cancel = false, reverse = false) => {
      const touch = (type, offset = 0) =>
        cdp.send("Input.dispatchTouchEvent", {
          type,
          touchPoints: type === "touchStart" || type === "touchMove" ? [{ x: x + offset, y }] : [],
        });
      if (cdp) await touch("touchStart");
      else {
        await page.mouse.move(x, y);
        await page.mouse.down();
      }
      for (let step = 1; step <= 6; step++) {
        const offset = (step / 6) * ratio * travel;
        if (cdp) await touch("touchMove", offset);
        else await page.mouse.move(x + offset, y);
      }
      await page.waitForFunction(
        ([start, distance]) => {
          const thumb = document.querySelector('button[aria-label="提交清理任务"]');
          return thumb && thumb.getBoundingClientRect().x + thumb.offsetWidth / 2 >= start + distance - 2;
        },
        [x, travel * ratio],
      );
      if (reverse) {
        if (cdp) await touch("touchMove");
        else await page.mouse.move(x, y);
      }
      if (cdp) await touch(cancel ? "touchCancel" : "touchEnd");
      else await page.mouse.up();
    };
    const reset = () =>
      page.waitForFunction((start) => {
        const thumb = document.querySelector('button[aria-label="提交清理任务"]');
        return thumb && Math.abs(thumb.getBoundingClientRect().x + thumb.offsetWidth / 2 - start) < 1;
      }, x);
    await drag(0.55);
    await reset();
    await drag(0.95, false, true);
    await reset();
    await knob.waitFor();
    assert.equal(await button("确认提交清理任务").count(), 0, "滑回起点不应打开点击确认");
    if (cdp) {
      await drag(0.96, true);
      await reset();
    }
    assert.equal(requests.length, 0);
    const response = page.waitForResponse(
      (r) => r.url().endsWith("/api/v1/jobs") && r.request().method() === "POST",
    );
    await drag(1);
    await response;
    await reset();
    assert.deepEqual(requests, [{ type: "cleanup", scope: "derived_cache" }]);
    await knob.focus();
    await page.keyboard.press("Enter");
    await button("确认提交清理任务").waitFor();
    assert(await button("取消").evaluate((el) => el === document.activeElement));
    await page.keyboard.press("Escape");
    await knob.waitFor();
    assert(await knob.evaluate((el) => el === document.activeElement));
    await page.keyboard.press("Space");
    await button("确认提交清理任务").waitFor();
    await button("取消").click();
    assert(await knob.evaluate((el) => el === document.activeElement));
    assert.equal(requests.length, 1);
    await button("关闭弹窗").click();
    console.log("✓ 清理滑块跟手移动，短滑、反向滑动和中断复位，完整滑动只提交一次，键盘确认可取消并恢复焦点");
  } finally {
    await page.unroute("**/api/v1/jobs", intercept);
    await cdp?.detach();
  }
}
