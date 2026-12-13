import assert from "node:assert/strict";

export function avatarTest(id) {
  let image;
  async function respond(path, request, response) {
    if (path === "/me/avatar/authorize") {
      assert.equal(request.method, "POST");
      assert.equal(request.headers["content-type"], "application/json");
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      assert.deepEqual(JSON.parse(Buffer.concat(chunks).toString()), {});
      return response
        .writeHead(200, { "Content-Type": "application/json" })
        .end(JSON.stringify({ upload_token: null }));
    }
    if (path === "/me/avatar") {
      if (request.method === "DELETE") {
        image = undefined;
        return response.writeHead(204).end();
      }
      assert.equal(request.method, "PUT");
      assert.equal(request.headers["content-type"], "image/jpeg");
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      image = Buffer.concat(chunks);
      assert.equal(image.readUInt16BE(), 0xffd8);
      assert(image.length <= 128 * 1024);
      return response
        .writeHead(200, { "Content-Type": "application/json" })
        .end(JSON.stringify({ avatar_id: id }));
    }
    if (path === "/me/avatar/" + id && image) {
      return response.writeHead(200, { "Content-Type": "image/jpeg" }).end(image);
    }
    throw new Error("意外的本地接口 " + path);
  }

  async function test({ page, go, button, check }) {
    await go("reader/personal");
    const edit = button("修改头像");
    await edit.waitFor();
    assert.doesNotMatch(await page.locator("main").innerText(), /显示偏好|退出登录/);
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(await page.locator("nav:visible").getByText("搜索", { exact: true }).count(), 0);
    await edit.click();
    const file = page.locator('input[aria-label="头像图片"]');
    await file.setInputFiles({ name: "broken.jpg", mimeType: "image/jpeg", buffer: Buffer.from("abc") });
    await page.locator(".avatar-preview [role=alert]").waitFor();
    const png = await page.evaluate(() => {
      const canvas = document.createElement("canvas");
      canvas.width = 480;
      canvas.height = 320;
      const ctx = canvas.getContext("2d");
      const gradient = ctx.createLinearGradient(0, 0, 480, 100);
      gradient.addColorStop(0, "#006455");
      gradient.addColorStop(1, "#ffee83");
      ctx.fillStyle = gradient;
      ctx.fillRect(0, 0, 480, 320);
      return canvas.toDataURL("image/png").split(",")[1];
    });
    const data = { name: "photo.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") };
    await file.setInputFiles(data);
    const preview = page.locator(".avatar-preview canvas");
    const frame = () => preview.evaluate((canvas) => canvas.toDataURL());
    const before = await frame();
    const zoom = page.getByLabel("缩放头像");
    await zoom.press("ArrowRight");
    await preview.press("ArrowLeft");
    assert.notEqual(await frame(), before);
    await file.setInputFiles(data);
    await page.waitForFunction(() => document.querySelector(".avatar-zoom input")?.value === "1");
    assert.equal(await frame(), before);
    await check("大字号下的头像裁剪与缩放", [320, 390, 1024]);
    await button("保存头像").click();
    await page.waitForFunction(
      () =>
        [...document.querySelectorAll(".user-initial img")].filter((el) => el.naturalWidth === 256).length >=
        2,
    );
    await page.reload();
    await page.waitForFunction(() => document.querySelector(".edit-avatar img")?.naturalWidth === 256);
    await edit.click();
    await button("恢复默认头像").click();
    await button("确认恢复").click();
    await page.locator(".edit-avatar img").waitFor({ state: "detached" });
    assert.equal(image, undefined);
    console.log("✓ 头像文件校验、重新选择、上传、导航栏同步、重载与恢复默认");
  }

  return { respond, test, current: () => (image ? id : null) };
}
