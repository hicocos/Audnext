import assert from "node:assert/strict";

// CSS.supports() can accept a filter that does not change a single pixel.
// Compare the production dock over the same pattern with/without displacement.
async function refraction(page, dock) {
  await page.waitForFunction(() => document.documentElement.hasAttribute("data-optics"));
  assert.match(await dock.evaluate((el) => getComputedStyle(el).backdropFilter), /lens-dock/);
  const layer = await page.evaluateHandle(() => {
    const target = document.createElement("div");
    Object.assign(target.style, {
      position: "fixed",
      inset: "0",
      zIndex: "29",
      pointerEvents: "none",
      background: "repeating-linear-gradient(45deg, #000 0 24px, #fff 24px 48px)",
    });
    document.body.append(target);
    return target;
  });
  const image = async () => (await dock.screenshot()).toString("base64");
  const actual = await image();
  const map = page.locator("#lens-dock feDisplacementMap");
  const scale = await map.getAttribute("scale");
  await map.evaluate((el) => el.setAttribute("scale", "0"));
  const baseline = await image();
  await map.evaluate((el, scale) => el.setAttribute("scale", scale), scale);
  await layer.evaluate((el) => el.remove());
  await layer.dispose();
  const difference = await page.evaluate(
    async (images) => {
      const [a, b] = await Promise.all(
        images.map(async (image) => {
          const png = Uint8Array.from(atob(image), (c) => c.charCodeAt(0));
          const bitmap = await createImageBitmap(new Blob([png], { type: "image/png" }));
          const { width, height } = bitmap;
          const ctx = new OffscreenCanvas(width, height).getContext("2d");
          ctx.drawImage(bitmap, 0, 0);
          bitmap.close();
          return ctx.getImageData(0, 0, width, height).data;
        }),
      );
      let changed = 0;
      for (let i = 0; i < a.length; i += 4) if (Math.abs(a[i] - b[i]) > 2) changed++;
      return changed;
    },
    [actual, baseline],
  );
  assert(difference > 30, "开启折射后条纹像素变化不足 " + difference);
  console.log("✓ 玻璃折射像素差异", difference);
}

export async function testOptics(page) {
  const chromium = page.context().browser()?.browserType().name() === "chromium";
  await page.setViewportSize({ width: 390, height: 844 });
  const dock = page.locator(".liquid-dock-shell");
  await dock.waitFor();
  const links = dock.getByRole("link");
  assert.deepEqual(await links.allTextContents(), ["首页", "书架", "收藏", "我的"]);
  const align = async () =>
    page.waitForFunction(() => {
      const lens = document.querySelector(".dock-track .liquid-lens")?.getBoundingClientRect();
      const item = document.querySelector(".dock-track [aria-current]")?.getBoundingClientRect();
      return item && lens && Math.abs(lens.x - item.x) < 1.5 && Math.abs(lens.width - item.width) < 1.5;
    });
  await align();
  if (chromium) {
    await refraction(page, dock);
    await page.emulateMedia({ contrast: "more" });
    await page.waitForFunction(() => !document.documentElement.hasAttribute("data-optics"));
    assert.equal(await dock.evaluate((el) => getComputedStyle(el).backdropFilter), "none");
    await page.emulateMedia({ contrast: "no-preference" });
  }
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await links.first().hover();
  await page.waitForFunction(() => document.querySelector(".liquid-dock-shell[data-lit]"));
  const glintX = await dock.evaluate((el) => el.style.getPropertyValue("--light-x"));
  await links.nth(1).hover();
  await page.waitForFunction(
    (x) => document.querySelector(".liquid-dock-shell")?.style.getPropertyValue("--light-x") !== x,
    glintX,
  );
  await page.mouse.move(0, 0);
  assert.equal(await dock.getAttribute("data-lit"), null);

  const first = await links.nth(0).boundingBox();
  const second = await links.nth(1).boundingBox();
  const x = first.x + first.width / 2,
    y = first.y + first.height / 2;
  const dx = second.x - first.x;
  const cdp = chromium ? await page.context().newCDPSession(page) : null;
  try {
    async function drag(cancel) {
      const touch = (type, fraction) =>
        cdp.send("Input.dispatchTouchEvent", {
          type,
          touchPoints: fraction == null ? [] : [{ x: x + dx * fraction, y }],
        });
      if (cdp) await touch("touchStart", 0);
      else {
        await page.mouse.move(x, y);
        await page.mouse.down();
      }
      for (let step = 1; step <= 6; step++) {
        if (cdp) await touch("touchMove", step / 6);
        else await page.mouse.move(x + (dx * step) / 6, y);
      }
      await page.waitForFunction((target) => {
        const lens = document.querySelector(".dock-track[data-dragging] .liquid-lens");
        return lens && Math.abs(lens.getBoundingClientRect().x - target) < 3;
      }, second.x);
      if (cdp) await touch(cancel ? "touchCancel" : "touchEnd");
      else {
        if (cancel) await page.mouse.move(x + dx, y - 90);
        await page.mouse.up();
      }
    }
    const route = page.url();
    await drag(true);
    await align();
    assert.equal(page.url(), route);
    await drag(false);
    await page.waitForURL(/#\/reader\/catalog$/);
    await align();
    await page.emulateMedia({ reducedMotion: "reduce" });
    await links.first().click();
    await page.waitForURL(/#\/reader$/);
    await align();
    assert.equal(await dock.getAttribute("data-lit"), null);
    console.log("✓ 导航拖动、取消、选中态、动态高光和减少动态效果");
  } finally {
    await cdp?.detach();
  }
}
