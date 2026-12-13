/** Packaged build, real sandbox and CSP. All API and vendor traffic is local to the test. */
import assert from "node:assert/strict";
import { launchBrowser, serveBuild, waitForLayout } from "./browser.mjs";

const { server, origin, errors } = await serveBuild();
const browser = await launchBrowser();
const id = "d".repeat(32);
let administrator = true;
let rejectCredential = false;
let riskType = null;
let writes = 0;
const identity = {
  user_id: "10000000-0000-4000-8000-000000000001",
  device: { device_id: "10000000-0000-4000-8000-000000000002" },
};
let signedIn = true;
let result = "success";
let submissions = 0;
let registrations = 0;
let registrationSession = true;
let holdChallenge;
const challenges = [];
let scripts = 0;
let tests = 0;
const avatarSteps = [];
const claims = [];
const wallet = {
  enabled: true,
  membership_status: "permanent",
  points_per_day: 10,
  balance: 0,
  items: [],
  rewards: {
    checkin_points: 2, streak_bonus: 0, listen_minutes: 1, listen_points: 5, weekly_bonus: 0,
    week_discount: 0, month_discount: 0, year_discount: 0,
  },
  progress: {
    day: "2026-03-06", checked_in: false, streak: 0, listened_ms: 60000,
    week: [], listening_claimed: false, listening_days: 0,
  },
};
let allowUpload = false;
const permit = "u".repeat(43);
let config = {
  revision: 1,
  enabled: false,
  key_available: true,
  provider: null,
  policy: {
    scenes: {
      login: null, invite: null, join: null, registration_code: null, recover: null, avatar: null, checkin: null,
    },
    language: "auto",
    timeout_ms: 10000,
    hide_success: true,
    outside_close: true,
    check_ip: false,
    login_after: 0,
    invite_after: 0,
  },
};
const publicSite = () => ({
  name: "测试书库",
  registration: "invite",
  maintenance: false,
  web_playback: true,
  registration_email_required: false,
  announcement: "",
  contact: "",
  help: "",
  version: 1,
  geetest: config.enabled
    ? {
        ...config.policy,
        scenes: {
          login: { mode: "slide", captcha_id: id, after: config.policy.login_after },
          avatar: { mode: "slide", captcha_id: id, after: 0 },
          checkin: { mode: config.policy.scenes.checkin, captcha_id: id, after: 0 },
          join: { mode: "slide", captcha_id: id, after: 0 },
          invite: { mode: "slide", captcha_id: id, after: 0 },
        },
      }
    : undefined,
});

try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 912 }, reducedMotion: "reduce" });
  page.setDefaultTimeout(7500);
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (/violates|Content Security Policy|Uncaught/.test(m.text())) errors.push(m.text());
  });
  await page.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.href === "https://static.geetest.com/v4/gt4.js") {
      scripts++;
      const expected = riskType;
      riskType = null;
      // The script must be denied all access to the page and the site session.
      return route.fulfill({
        contentType: "application/javascript",
        body: `
        window.initGeetest4 = (options, init) => {
          let leaked = false;
          try { leaked = !!parent.document; } catch {}
          if (leaked || options.product !== "bind" || options.captchaId !== "${id}") throw new Error("isolation");
          if ((options.riskType ?? null)!==${JSON.stringify(expected)} || "captcha_key" in options) throw new Error("riskType");
          let success, close, error;
          init({
            onReady(fn){ fn(); document.body.dataset.ready="true"; }, onError(fn){ error=fn; }, onSuccess(fn){ success=fn; }, onClose(fn){ close=fn; },
            showCaptcha(){ ({ success, cancel:close, error })["${result}"](); },
            getValidate(){ return { lot_number:"abc", captcha_output:"out", pass_token:"pass", gen_time:1700000000, extra:true }; }
          });
        };
      `,
      });
    }
    if (url.origin !== origin) {
      errors.push("unexpected network request " + url.origin);
      return route.abort();
    }
    if (!url.pathname.startsWith("/api/v1/")) return route.continue();
    const reply = (json, status = 200) => route.fulfill({ json, status });
    const empty = () => route.fulfill({ status: 204 });
    const path = url.pathname.slice("/api/v1".length);
    if (path === "/site") return reply(publicSite());
    if (path === "/auth/refresh") return signedIn ? reply(identity) : reply({ code: "UNAUTHENTICATED" }, 401);
    if (path === "/me")
      return reply({
        username: "admin",
        administrator,
        can_operate: true,
        can_scan: true,
        preferences: { theme: "light", font_size: 100 },
        limits: { admin_batch: 20 },
      });
    if (path === "/me/presence") return empty();
    if (path === "/me/listening") return reply({ totals: { listened_ms: 0 }, series: [] });
    if (path === "/me/membership-points" && !administrator) return reply(wallet);
    if (path === "/me/membership-points/claim") {
      const body = req.postDataJSON();
      assert.equal(body.day, wallet.progress.day);
      claims.push(body.task);
      if (body.task === "checkin") {
        assert.equal(body.geetest?.pass_token, "pass");
        if (claims.length === 1) return reply({ code: "GEETEST_FAILED", message: "签到验证未通过" }, 403);
        wallet.progress.checked_in = true;
        wallet.balance += 2;
      } else {
        assert.deepEqual(body, { task: "listening", day: wallet.progress.day });
        wallet.progress.listening_claimed = true;
        wallet.balance += 5;
      }
      return reply(wallet);
    }
    if (path === "/me/avatar/authorize") {
      assert.equal(req.method(), "POST");
      if (administrator) {
        assert.deepEqual(req.postDataJSON(), {});
        avatarSteps.push("admin");
        return reply({ upload_token: null });
      }
      assert.deepEqual(Object.keys(req.postDataJSON()), ["geetest"]);
      assert.equal(req.postDataJSON().geetest.pass_token, "pass");
      avatarSteps.push("authorize");
      if (!allowUpload) return reply({ code: "GEETEST_FAILED", message: "本次验证未通过" }, 403);
      return reply({ upload_token: permit });
    }
    if (path === "/me/avatar") {
      assert.equal(req.method(), "PUT");
      assert.equal(req.headers()["x-avatar-upload"], administrator ? undefined : permit);
      assert.equal(req.headers()["content-type"], "image/jpeg");
      avatarSteps.push("jpeg");
      return reply({ avatar_id: identity.user_id });
    }
    if (path === "/me/avatar/" + identity.user_id) return route.fulfill({ status: 404 });
    if (path === "/admin/geetest") {
      if (req.method() === "PUT") {
        const values = req.postDataJSON();
        assert.equal(values.revision, config.revision);
        assert.deepEqual(Object.keys(values).sort(), ["enabled", "policy", "revision"]);
        writes++;
        config = { ...config, ...values, revision: config.revision + 1 };
      }
      return reply(config);
    }
    if (path === "/admin/geetest/credential") {
      const body = req.postDataJSON();
      assert.equal(body.revision, config.revision);
      if (req.method() === "DELETE") {
        assert.deepEqual(Object.keys(body), ["revision"]);
        config.provider = null;
        config.enabled = false;
        for (const scene in config.policy.scenes) config.policy.scenes[scene] = null;
      } else {
        assert.equal(req.method(), "POST");
        assert.equal(body.captcha_id, id);
        assert.equal(body.name, undefined);
        assert.equal(body.mode, undefined);
        assert.equal(body.geetest?.pass_token, "pass");
        if (!config.provider) assert.equal(body.captcha_key, "s".repeat(32));
        else if (!rejectCredential) assert.equal(body.captcha_key, undefined);
        if (rejectCredential) return reply({ code: "GEETEST_FAILED", message: "凭据校验未通过" }, 403);
        config.provider = { captcha_id: id, verified: true };
      }
      writes++;
      config.revision++;
      return reply(config);
    }
    if (path === "/geetest/challenge" || path === "/admin/geetest/challenge") {
      const body = req.postDataJSON();
      const mode = body.scene ? config.policy.scenes[body.scene] : body.mode;
      if (body.scene) assert.deepEqual(Object.keys(body), ["scene"]);
      else assert.equal(body.revision, config.revision);
      if (body.scene === "join") {
        challenges.push(body.scene);
        if (holdChallenge) await holdChallenge;
      }
      riskType = mode === "smart" ? null : mode === "slide" ? "slide|signed" : "ai|signed";
      return reply({ mode, captcha_id: id, risk_type: riskType });
    }
    if (path === "/auth/join") {
      registrations++;
      const body = req.postDataJSON();
      assert.equal(body.username, "newReader");
      assert.equal(body.invite, "ABCD23456EFG");
      assert.equal(body.geetest?.pass_token, "pass");
      assert(body.web_device_name && !body.device_id && !body.transport);
      return reply(registrationSession ? { ...identity, transport: "web" } : { user_id: identity.user_id }, 201);
    }
    if (path === "/auth/login" || path === "/admin/geetest/test") {
      const body = req.postDataJSON();
      if (path === "/auth/login") {
        submissions++;
        if (body.username === "operator" && !body.geetest) return reply(identity);
        if (!body.geetest) return reply({ code: "GEETEST_REQUIRED" }, 403);
      }
      assert.deepEqual(body.geetest, {
        lot_number: "abc",
        captcha_output: "out",
        pass_token: "pass",
        gen_time: "1700000000",
      });
      if (path === "/admin/geetest/test") {
        assert(["slide", "invisible", "smart"].includes(body.mode));
        assert.equal(body.revision, config.revision);
        tests++;
        return empty();
      }
      return reply({ code: "UNAUTHENTICATED" }, 401);
    }
    return reply({ items: [], unread: 0, next_cursor: null });
  });
  const button = (name) => page.getByRole("button", { name, exact: true });
  const field = (name) => page.getByLabel(name, { exact: true });
  await page.goto(origin + "/app/#/admin/geetest");
  const toggle = (name) => page.getByRole("switch", { name, exact: true });
  const editor = page.locator("dialog.audnext-dialog");
  const idField = field("验证 ID（captcha_id）");
  const keyField = field("验证密钥（captcha_key）");
  const checks = page.locator(".geetest-choices [role=switch]");
  const snap = async (name, width, height = 844) => {
    await page.setViewportSize({ width, height });
    await waitForLayout(page);
    await page.evaluate(() => window.scrollTo(0, 0));
    await page.waitForTimeout(170);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    assert.deepEqual(
      await page
        .locator(".geetest-credentials, .geetest-scenes, .dialog-panel")
        .evaluateAll((items) =>
          items.filter((item) => item.scrollWidth > item.clientWidth + 1).map((item) => item.className),
        ),
      [],
    );
    if (process.env.GEETEST_SCREENSHOTS)
      await page.screenshot({
        path: process.env.GEETEST_SCREENSHOTS + "/geetest-" + name + "-" + width + ".png",
      });
  };
  await button("添加极验").waitFor();
  assert.equal(await checks.count(), 7);
  assert(await toggle("启用人机验证").isDisabled());
  assert(await toggle("上传头像").isDisabled());
  assert(await button("全部开启").isDisabled());
  await snap("empty", 390);
  await button("添加极验").click();
  assert.equal(await editor.locator("select").count(), 0);
  assert.equal(await editor.locator("input").count(), 2);
  await snap("edit", 390);
  await idField.fill(id);
  await keyField.fill("s".repeat(32));
  result = "cancel";
  await button("验证并保存").click();
  await editor.getByText("已取消人机验证").waitFor();
  assert.equal(writes, 0);
  result = "success";
  rejectCredential = true;
  await button("验证并保存").click();
  await editor.getByText("凭据校验未通过").waitFor();
  assert.equal(writes, 0);
  assert.equal(config.provider, null);
  rejectCredential = false;
  await button("验证并保存").click();
  await editor.waitFor({ state: "detached" });
  await button("测试验证").waitFor();
  assert.equal(config.enabled, false);
  assert.equal(writes, 1);
  assert.equal(await keyField.count(), 0);
  assert(!(await page.locator("main").innerText()).includes(id));
  assert.equal(await button("添加极验").count(), 0);
  assert.equal(await button("添加方式").count(), 0);
  await button("编辑凭据").click();
  assert.equal(await keyField.inputValue(), "");
  await keyField.fill("s".repeat(32));
  rejectCredential = true;
  await button("验证并保存").click();
  await editor.getByText("凭据校验未通过").waitFor();
  assert(config.provider.verified);
  assert.equal(writes, 1);
  rejectCredential = false;
  await button("取消").click();
  config.provider.verified = false;
  await page.reload();
  await button("验证并保存").waitFor();
  assert(await toggle("账号登录").isDisabled());
  await snap("legacy", 390, 980);
  await button("验证并保存").click();
  await page.getByText("已验证", { exact: true }).waitFor();
  assert.equal(writes, 2);
  assert.equal(config.enabled, false);
  await toggle("账号登录").click();
  await field("账号登录验证方法").selectOption("slide");
  await button("全部开启").click();
  assert.equal(await field("账号登录验证方法").inputValue(), "slide");
  const selects = page.locator(".geetest-choices select");
  assert.equal(await selects.count(), 7);
  for (const select of await selects.all()) {
    assert.deepEqual(await select.locator("option").allTextContents(), [
      "极验 · 智能验证",
      "极验 · 滑动验证",
      "极验 · 无感验证",
    ]);
  }
  await field("上传头像验证方法").selectOption("slide");
  await field("每日签到验证方法").selectOption("slide");
  await field("检查邀请码验证方法").selectOption("invisible");
  await button("编辑凭据").click();
  await button("验证并保存").click();
  await editor.waitFor({ state: "detached" });
  assert.equal(writes, 3);
  assert.deepEqual(Object.values(config.policy.scenes), Array(7).fill(null));
  assert.equal(await field("检查邀请码验证方法").inputValue(), "invisible");
  await page.getByText("高级设置", { exact: true }).click();
  await toggle("拦截高频 IP").click();
  await page.getByText("高级设置", { exact: true }).click();
  await button("保存设置").click();
  await page.locator(".rule-submit").waitFor({ state: "detached" });
  assert.equal(config.enabled, false);
  assert.equal(config.policy.scenes.login, "slide");
  assert.equal(config.policy.scenes.avatar, "slide");
  assert.equal(config.policy.scenes.checkin, "slide");
  assert.equal(await page.locator(".geetest-scenes").getByText(/头像在本机裁剪|滑动和无感需要/).count(), 0);
  assert.equal(config.policy.scenes.recover, "smart");
  assert(config.policy.check_ip);
  for (const [width, height] of [
    [320, 680],
    [390, 1060],
    [1280, 920],
  ])
    await snap("scenes", width, height);
  await button("测试验证").click();
  for (const method of ["smart", "invisible", "slide"]) {
    await field("验证方法").selectOption(method);
    await button("开始测试").click();
    await editor.getByText("测试通过", { exact: true }).waitFor();
  }
  assert.equal(tests, 3);
  await editor.getByRole("button", { name: "关闭", exact: true }).click();
  await toggle("启用人机验证").click();
  await button("保存设置").click();
  await editor.getByText(/站点管理员自动免验/).waitFor();
  await button("确认保存").click();
  await page.getByText("运行中", { exact: true }).waitFor();
  assert(config.enabled);
  const live = structuredClone(config);
  await button("编辑凭据").click();
  await button("删除极验").click();
  await editor.getByText(/上传头像/).waitFor();
  await button("确认删除").click();
  await button("添加极验").waitFor();
  assert.equal(config.provider, null);
  assert(!config.enabled);
  assert(await toggle("账号登录").isDisabled());
  config = live;
  console.log("✓ 固定服务，保存先验证，失败不写入，旧密钥复验，七个场景三选一，逐项测试及删除");
  administrator = false;
  await page.goto(origin + "/app/#/reader/personal");
  await page.reload();
  const checkin = button("签到 +2 分");
  result = "cancel";
  await checkin.click();
  await page.getByText("已取消人机验证", { exact: true }).waitFor();
  assert.deepEqual(claims, []);
  result = "success";
  await checkin.click();
  await page.getByText("签到验证未通过", { exact: true }).waitFor();
  await checkin.click();
  await button("已签到").waitFor();
  const beforeAvatar = scripts;
  await button("领取 +5 分").click();
  await button("已领取").waitFor();
  assert.equal(scripts, beforeAvatar);
  assert.deepEqual(claims, ["checkin", "checkin", "listening"]);
  console.log("✓ 签到取消不提交，验证失败可重试，通过后显示已签到，听书领奖不加载极验");
  await button("修改头像").click();
  const png = await page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 480;
    canvas.height = 320;
    return canvas.toDataURL("image/png").split(",")[1];
  });
  await field("头像图片").setInputFiles({
    name: "local.png",
    mimeType: "image/png",
    buffer: Buffer.from(png, "base64"),
  });
  await field("缩放头像").press("ArrowRight");
  await page.locator(".avatar-preview canvas").press("ArrowLeft");
  assert.deepEqual(avatarSteps, []);
  assert.equal(scripts, beforeAvatar);
  result = "cancel";
  await button("保存头像").click();
  await page.getByText("已取消人机验证", { exact: true }).first().waitFor();
  assert.deepEqual(avatarSteps, []);
  result = "success";
  await button("保存头像").click();
  await page.getByText("本次验证未通过", { exact: true }).first().waitFor();
  assert.deepEqual(avatarSteps, ["authorize"]);
  allowUpload = true;
  await button("保存头像").click();
  await page.locator(".avatar-preview").waitFor({ state: "detached" });
  assert.deepEqual(avatarSteps, ["authorize", "authorize", "jpeg"]);
  console.log("✓ 选图和裁剪不传图，拒绝或取消不上传，服务端签发凭证后才发送 JPEG");
  administrator = true;
  const beforeAdmin = scripts;
  await page.reload();
  await button("修改头像").click();
  await field("头像图片").setInputFiles({
    name: "local.png",
    mimeType: "image/png",
    buffer: Buffer.from(png, "base64"),
  });
  await button("保存头像").click();
  await page.locator(".avatar-preview").waitFor({ state: "detached" });
  assert.deepEqual(avatarSteps.slice(-2), ["admin", "jpeg"]);
  assert.equal(scripts, beforeAdmin);
  console.log("✓ 管理员头像仍由本站鉴权，未加载极验");
  signedIn = false;
  await page.goto(origin + "/");
  const password = page.locator("#auth-pass");
  await page.locator("#auth-name").fill("reader");
  await password.fill("only-a-local-fixture");
  result = "cancel";
  await button("登录").click();
  await page.getByText("已取消人机验证", { exact: true }).first().waitFor();
  assert.equal(submissions, 1);
  assert.equal(await password.inputValue(), "only-a-local-fixture");
  result = "error";
  await button("登录").click();
  await page
    .getByText(/无法加载人机验证/)
    .first()
    .waitFor();
  assert.equal(submissions, 2);
  result = "success";
  await button("登录").click();
  await page
    .getByText(/登录失败，请检查账号/)
    .first()
    .waitFor();
  assert.equal(submissions, 4);
  assert.equal(await page.locator(".captcha-dialog").count(), 0);
  config.policy.login_after = 1;
  await page.reload();
  await page.locator("#auth-name").fill("reader");
  await password.fill("only-a-local-fixture");
  await button("登录").click();
  await page
    .getByText(/登录失败，请检查账号/)
    .first()
    .waitFor();
  assert.equal(submissions, 6);
  const beforeLogin = scripts;
  config.policy.login_after = 0;
  await page.reload();
  await page.locator("#auth-name").fill("operator");
  await password.fill("only-a-local-fixture");
  await button("登录").click();
  await page.locator("#auth-pass").waitFor({ state: "detached" });
  assert.equal(scripts, beforeLogin);
  assert.equal(submissions, 7);
  assert.deepEqual(errors, []);
  console.log("✓ 沙箱隔离、取消、加载失败、重新验证和触发次数");

  administrator = false;
  config.policy.scenes.join = "slide";
  const fillRegistration = async () => {
    await page.goto(origin + "/app/");
    await button("使用邀请码注册").click();
    await page.locator("#auth-name").fill("newReader");
    await password.fill("only-a-local-fixture");
    await page.locator("#signup-invite").fill("ABCD23456EFG");
  };
  const submitRegistration = button("注册并登录");
  const captcha = page.locator("dialog.captcha-dialog");
  const warmed = page.frameLocator(".captcha-dialog iframe").locator('body[data-ready="true"]');
  const beforeRegistration = scripts;
  await fillRegistration();
  await warmed.waitFor({ state: "attached" });
  assert.equal(await captcha.isVisible(), false);
  assert.equal(registrations, 0);
  assert.equal(scripts, beforeRegistration + 1);
  await submitRegistration.click();
  await password.waitFor({ state: "detached" });
  assert.equal(registrations, 1);
  assert.equal(submissions, 7);
  assert.equal(scripts, beforeRegistration + 1);
  assert.deepEqual(challenges, ["join"]);
  assert.equal(await captcha.count(), 0);
  assert.equal(
    await page.evaluate(() => localStorage.getItem("audiobook:device-folded:newreader")),
    identity.device.device_id,
  );
  console.log("✓ 填表时提前就绪，提交注册只验证一次，直接进入新账号，未再发送密码登录请求");

  await fillRegistration();
  await warmed.waitFor({ state: "attached" });
  await button("返回登录").click();
  await captcha.waitFor({ state: "detached" });
  let release;
  holdChallenge = new Promise((resolve) => {
    release = resolve;
  });
  await fillRegistration();
  await submitRegistration.click();
  await captcha.getByRole("status").waitFor();
  await button("取消验证").click();
  await page.getByText("已取消人机验证", { exact: true }).waitFor();
  holdChallenge = undefined;
  release();
  assert.equal(registrations, 1);
  assert.equal(await password.inputValue(), "only-a-local-fixture");
  registrationSession = false;
  await submitRegistration.click();
  await page.getByText("账号已创建，请使用刚设置的密码登录。").waitFor();
  assert.equal(await password.inputValue(), "");
  assert.equal(await page.locator("#auth-name").inputValue(), "newReader");
  assert.equal(registrations, 2);
  assert.equal(submissions, 7);
  assert.equal(await captcha.count(), 0);
  assert.deepEqual(errors, []);
  console.log("✓ 离开表单释放预加载，参数未返回时可取消，重试成功但未签发会话时只提示登录");
} catch (error) {
  console.error(errors);
  const page = browser.contexts()[0]?.pages()[0];
  if (page)
    console.error(
      (
        await page
          .locator("body")
          .innerText()
          .catch(() => "")
      ).slice(-540),
    );
  throw error;
} finally {
  await browser.close();
  server.close();
}
