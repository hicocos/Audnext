import assert from "node:assert/strict";

/** Advance multiple poll periods without keeping the test asleep for minutes.
 * Requests still hit the fixture so a fetch made while "offline" is observable. */
export async function testVisibleRefresh(browser, origin, branchKey, errors) {
  const page = await browser.newPage({ serviceWorkers: "block" });
  const polls = [];
  const routes = ["/me/notifications/summary", "/me/presence", "/site"];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("request", (req) => {
    const path = new URL(req.url()).pathname.slice("/api/v1".length);
    if (routes.includes(path)) polls.push(path);
  });
  await page.clock.install();
  await page.addInitScript(() => {
    window.visible = (show) => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        value: show ? "visible" : "hidden",
      });
      document.dispatchEvent(new Event("visibilitychange"));
    };
    window.online = (value) => {
      Object.defineProperty(navigator, "onLine", { configurable: true, value });
      window.dispatchEvent(new Event(value ? "online" : "offline"));
    };
    const key = Storage.prototype.key;
    window.scans = 0;
    Storage.prototype.key = function (index) {
      if (this === localStorage) window.scans++;
      return key.call(this, index);
    };
  });
  const settle = async () => {
    await page.evaluate(
      () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
    );
    await page.waitForLoadState("networkidle");
    return polls.splice(0).sort();
  };
  try {
    await page.goto(origin + "/app/#/reader");
    await page.getByRole("button", { name: "继续收听" }).waitFor();
    assert.deepEqual(await settle(), routes);
    await page.evaluate(() => window.visible(false));
    await page.clock.fastForward(110_000);
    assert.deepEqual(await settle(), []);
    await page.evaluate(() => window.visible(true));
    assert.deepEqual(await settle(), routes);
    const scans = await page.evaluate((key) => {
      window.visible(false);
      window.visible(true);
      window.online(false);
      window.dispatchEvent(new StorageEvent("storage", { key }));
      return window.scans;
    }, branchKey);
    await page.clock.fastForward(135_000);
    await page.evaluate(() => {
      window.visible(false);
      window.visible(true);
    });
    assert.deepEqual(await settle(), []);
    assert.equal(await page.evaluate(() => window.scans), scans);
    await page.evaluate(() => window.online(true));
    assert.deepEqual(await settle(), routes);
    assert((await page.evaluate(() => window.scans)) > scans);
    console.log("✓ 隐藏与离线暂停轮询，快速切换不重复读取，重连只刷新一次并唤醒进度同步");
  } finally {
    await page.close();
  }
}
