/**
 * Decode real, generated PCM on a loopback origin. No library, user data or
 * browser audio output is required for the default headless Chromium run.
 */
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";
import { positionAt } from "../src/lib/position.ts";
import { launchBrowser, serveBuild } from "./browser.mjs";
import { appliedReceipt } from "./receipt.mjs";

const item = randomUUID(),
  version = randomUUID();
const identity = { user_id: randomUUID(), device: { device_id: randomUUID() } };
const library = { library_id: randomUUID(), name: "试听", availability: "online" };
const tracks = [0, 1].map((n) => ({
  track_id: randomUUID(),
  label: "音轨 " + (n + 1),
  ordinal: n + 1,
  duration_ms: 8000,
  offset_ms: n * 8000,
}));
const timeline = { media_version_id: version, duration_ms: 16000, tracks, chapters: [] };
const book = {
  timeline,
  item_id: item,
  media_version_id: version,
  library_id: library.library_id,
  revision: 1,
  title: "两条音轨",
  cover: null,
  description: null,
  tags: [],
  authors: [],
  series: [],
  narrators: [],
  aliases: [],
  availability: "available",
  favorite: false,
  duration_ms: timeline.duration_ms,
  permissions: { play: true, download: false, edit: false, publish: false },
};

// Two short, quiet tones. All sizes and offsets are in bytes.
function wave(hz) {
  const hzRate = 16000,
    samples = hzRate * 8,
    dataSize = samples * 2;
  const bytes = Buffer.alloc(44 + dataSize);
  bytes.write("RIFF", 0);
  bytes.writeUInt32LE(36 + dataSize, 4);
  bytes.write("WAVEfmt ", 8);
  bytes.writeUInt32LE(16, 16);
  bytes.writeUInt16LE(1, 20);
  bytes.writeUInt16LE(1, 22);
  bytes.writeUInt32LE(hzRate, 24);
  bytes.writeUInt32LE(hzRate * 2, 28);
  bytes.writeUInt16LE(2, 32);
  bytes.writeUInt16LE(16, 34);
  bytes.write("data", 36);
  bytes.writeUInt32LE(dataSize, 40);
  for (let n = 0; n < samples; n++)
    bytes.writeInt16LE(Math.round(180 * Math.sin((n * 2 * Math.PI * hz) / hzRate)), 44 + n * 2);
  return bytes;
}
const sounds = [wave(220), wave(330)];
const resources = tracks.map((t) => ({
  track_id: t.track_id,
  kind: "tracks",
  time_origin_ms: t.offset_ms,
  url: "/api/v1/media/" + version + "/tracks/" + t.track_id,
}));
const fetched = new Set(),
  created = [],
  selected = [],
  closed = new Set(),
  receipts = new Map();
let active,
  saved = null,
  revision = 0;

function sendTrack(index, req, res) {
  const data = sounds[index];
  const range = req.headers.range?.match(/^bytes=(\d+)-(\d*)$/);
  const from = Number(range?.[1] || 0),
    to = Math.min(Number(range?.[2] || data.length - 1), data.length - 1);
  if (from > to) {
    res.writeHead(416, { "Content-Range": "bytes */" + data.length }).end();
    return;
  }
  fetched.add(index);
  res.writeHead(range ? 206 : 200, {
    "Content-Type": "audio/wav",
    "Accept-Ranges": "bytes",
    "Content-Length": to - from + 1,
    "Cache-Control": "private, no-store",
    ...(range ? { "Content-Range": "bytes " + from + "-" + to + "/" + data.length } : {}),
  });
  res.end(data.subarray(from, to + 1));
}

function target(position) {
  return {
    state: "ready",
    mode: "direct",
    target_id: randomUUID(),
    timeline,
    session: active,
    position,
    resources,
  };
}

async function serveApi(path, req, res) {
  const media = resources.findIndex((r) => r.url === "/api/v1" + path);
  if (media !== -1) return sendTrack(media, req, res);
  const json = (data, status = 200) =>
    res.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(data));
  let raw = "";
  for await (const chunk of req) raw += chunk;
  const body = raw ? JSON.parse(raw) : null;
  switch (path) {
    case "/site":
      return json({
        name: "试听",
        registration: "closed",
        announcement: "",
        contact: "",
        help: "",
        version: 1,
        maintenance: false,
        web_playback: true,
      });
    case "/auth/refresh":
      return json(identity);
    case "/me":
      return json({ username: "reader", preferences: { theme: "light", font_size: 100 } });
    case "/me/notifications/summary":
      return json({ unread: 0, items: [] });
    case "/me/presence":
      return res.writeHead(204).end();
    case "/libraries":
      return json({ items: [library], next_cursor: null });
    case "/me/library-home":
      return json({
        counts: { readable_items: 1, in_progress_items: 0, completed_items: 1 },
        recently_added: [book],
        continue_series: [],
      });
    case "/me/continue":
      return json({ items: [], next_cursor: null });
    case "/items":
      return json({ items: [book], next_cursor: null });
    case "/items/" + item:
      return json(book);
    case "/items/" + item + "/progress":
      return json({ revision, position: saved });
    case "/items/" + item + "/bookmarks":
      return json({
        items: [
          { bookmark_id: randomUUID(), note: "过往片段", position: positionAt(timeline, 6000), revision: 1 },
          {
            bookmark_id: randomUUID(),
            note: "早期版本",
            position: { ...positionAt(timeline, 7000), media_version_id: randomUUID() },
            revision: 1,
          },
        ],
        next_cursor: null,
      });
    case "/items/" + item + "/completion":
      return json({ completed: false, revision: 0 });
    case "/playback/sessions": {
      assert(!active || closed.has(active.session_id), "旧播放名额尚未释放");
      assert.equal(body.item_id, item);
      assert.equal(body.device_id, identity.device.device_id);
      assert(body.capabilities.formats.some((f) => f.codec === "pcm_s16le"));
      assert(req.headers["idempotency-key"]);
      const position = body.start_position || saved || positionAt(timeline, 0);
      active = {
        session_id: randomUUID(),
        branch_id: randomUUID(),
        branch_mode: "progress",
        item_id: item,
        device_id: body.device_id,
        media_version_id: version,
        start_position: position,
        initial_base_revision: revision,
        state: "active",
        active_until: new Date(Date.now() + 300000).toISOString(),
        sync_deadline_at: new Date(Date.now() + 3600000).toISOString(),
      };
      created.push(structuredClone(body));
      return json(target(position), 201);
    }
    case "/playback/sessions/" + active?.session_id + "/playback":
      selected.push(body.position.book_ms);
      return json(target(body.position));
    case "/playback/sessions/" + active?.session_id + "/close":
      closed.add(active.session_id);
      return json({ ...active, state: "closed" });
    case "/sync/batches": {
      if (receipts.has(body.batch_id)) return json(receipts.get(body.batch_id));
      saved = body.events.at(-1).position;
      const receipt = appliedReceipt(body, ++revision);
      receipts.set(body.batch_id, receipt);
      return json(receipt);
    }
    default:
      throw new Error("未覆盖的接口 " + path);
  }
}

async function until(condition, message) {
  for (let i = 0; i < 80; i++) {
    if (condition()) return;
    await delay(50);
  }
  assert.fail(message);
}

const { server, origin, errors } = await serveBuild(serveApi);
let browser;
try {
  browser = await launchBrowser();
  const page = await browser.newPage({
    viewport: { width: 390, height: 844 },
    locale: "zh-CN",
    reducedMotion: "reduce",
    serviceWorkers: "block",
  });
  page.setDefaultTimeout(12_000);
  page.on("pageerror", (error) => errors.push(error.message));
  const pane = page.getByRole("dialog", { name: "播放器" });
  const button = (name, root = pane) => root.getByRole("button", { name, exact: true });
  const bar = pane.getByLabel("播放进度");
  await page.goto(origin + "/app/#/reader/book/" + item + "?at_ms=7000&version=" + version);
  await button("从 0:07 收听", page).waitFor();
  assert.equal(created.length, 0);
  await button("从 0:07 收听", page).click();
  await button("暂停").waitFor();
  assert.deepEqual(created[0].start_position, positionAt(timeline, 7000));
  await page.waitForFunction(
    () => Number(document.querySelector('dialog input[aria-label="播放进度"]')?.value) > 8250,
  );
  await button("暂停").click();
  const at = Number(await bar.inputValue());
  assert(at > 8200 && at < 14500);
  assert.deepEqual([...fetched], [0, 1]);
  await pane.getByRole("button", { name: /显示剩余时间$/ }).click();
  const remaining = pane.getByRole("button", { name: /显示总时长$/ });
  assert.equal(
    await remaining.innerText(),
    "剩余 0:" + String(Math.ceil((16000 - at) / 1000)).padStart(2, "0"),
  );
  await remaining.click();
  assert.equal(await bar.inputValue(), String(at));
  await bar.press("ArrowLeft");
  await until(() => selected.length > 0, "未请求跳转");
  assert(Math.abs(selected.at(-1) - (at - 5000)) < 100);
  await page.waitForFunction(
    () => Number(document.querySelector('dialog input[aria-label="播放进度"]')?.value) < 8000,
  );
  const control = button("播放");
  const baseline = await control.boundingBox();
  for (const name of ["目录", "定时", "1×", "书签", "更多"]) {
    await button(name).click();
    await pane.locator(".player-subpanel").waitFor();
    const rect = await control.boundingBox();
    assert(Math.abs(rect.y - baseline.y) < 2, name + " 面板移动了播放键");
    assert(rect.y + rect.height < 844, "播放键超出可视区");
  }
  await pane.getByText("按时间跳转", { exact: true }).click();
  const sec = pane.getByLabel("秒", { exact: true });
  await sec.fill("18");
  assert(await button("跳转").isDisabled());
  await sec.fill("11");
  await button("跳转").click();
  await until(() => selected.at(-1) === 11000, "未跳至指定时间");
  await button("书签").click();
  assert(await pane.getByRole("button", { name: /早期版本/ }).isDisabled());
  await pane.getByRole("button", { name: /过往片段/ }).click();
  await until(() => selected.at(-1) === 6000, "未跳至所存书签");
  await page.waitForFunction(
    () => Number(document.querySelector('dialog input[aria-label="播放进度"]')?.value) === 6000,
  );
  console.log("✓ 手机播放器切换工具位置稳定，手动跳转、书签与录音版本校验");

  const visibleInWindow = async (target, label) => {
    const rect = await target.boundingBox();
    const screen = page.viewportSize();
    assert(rect && rect.width > 0 && rect.x >= -1 && rect.y >= -1, label + " 未显示");
    assert(
      rect.x + rect.width <= screen.width + 1 && rect.y + rect.height <= screen.height + 1,
      label + " 超出可视区",
    );
    return rect;
  };
  for (const [width, height] of [
    [568, 320],
    [844, 390],
    [320, 568],
  ]) {
    await page.setViewportSize({ width, height });
    const center = await visibleInWindow(control, "播放键");
    for (const name of ["目录", "定时", "1×", "书签", "更多"]) {
      await visibleInWindow(button(name), name);
      await button(name).click();
      const panel = pane.locator(".player-subpanel");
      await panel.waitFor();
      assert(await panel.evaluate((node) => node.scrollWidth <= node.clientWidth + 1), name + " 横向溢出");
      const rect = await visibleInWindow(control, "播放键");
      assert(Math.abs(rect.y - center.y) < 2 && Math.abs(rect.x - center.x) < 2, name + " 移动了播放键");
    }
    await button("更多").click();
    await pane.locator(".player-subpanel").waitFor({ state: "detached" });
  }
  await page.setViewportSize({ width: 844, height: 390 });
  await button("收起播放器").click();
  const mini = page.getByRole("complementary", { name: "迷你播放器" });
  const nav = await visibleInWindow(page.getByRole("navigation", { name: "主导航" }), "横屏导航");
  const strip = await visibleInWindow(mini.locator(".player-strip"), "迷你播放器");
  assert(nav.x + nav.width <= strip.x && Math.abs(strip.y - nav.y) < 5, "播放器与底栏应并排");
  await mini.locator(".mini-info").click();
  await page.setViewportSize({ width: 390, height: 844 });
  await visibleInWindow(control, "旋转回竖屏的播放键");
  console.log("✓ 手机横竖屏切换、工具面板定位与横屏迷你播放器");
  await button("结束播放").click();
  await until(() => closed.size === 1 && saved?.book_ms === selected.at(-1), "未保存进度或释放名额");
  await page.waitForFunction(() => !Object.keys(localStorage).some((k) => k.includes(":branch:")));
  console.log("✓ 真实音频解码、跨轨、暂停、键盘跳转、同步收据和结束播放");
  saved = positionAt(timeline, timeline.duration_ms);
  await page.goto(origin + "/app/#/reader");
  await page.locator(".spot-actions button.button-tinted").click();
  await button("暂停", page).waitFor();
  assert.equal(created.length, 2);
  assert.equal(created[1].start_position, undefined);
  assert.equal(selected.at(-1), 0);
  await page.reload();
  await until(() => closed.size === 2, "刷新后未释放播放名额");
  console.log("✓ 已听完的书自动从头重播，刷新后释放播放名额");
  await page.close();

  const limited = await browser.newPage({ reducedMotion: "reduce", serviceWorkers: "block" });
  limited.setDefaultTimeout(12_000);
  limited.on("pageerror", (error) => errors.push(error.message));
  await limited.route(/\/ExpandedPlayer-[\w-]+\.js$/, (route) => route.abort());
  await limited.goto(origin + "/app/#/reader/book/" + item + "?at_ms=1000&version=" + version);
  await button("从 0:01 收听", limited).click();
  const fallback = limited.getByRole("dialog", { name: "播放器" });
  await fallback.getByRole("alert").filter({ hasText: "播放器面板加载失败" }).waitFor();
  await button("暂停", fallback).click();
  await button("播放", fallback).waitFor();
  await button("关闭弹窗", fallback).click();
  const dock = limited.getByRole("complementary", { name: "迷你播放器" });
  await button("播放", dock).click();
  await button("暂停", dock).waitFor();
  await button("结束播放", dock).click();
  await until(() => closed.size === 3, "播放面板加载失败后未释放播放名额");
  assert.deepEqual(errors, []);
  console.log("✓ 完整面板加载失败时仍能暂停、继续、结束播放并释放名额");
} catch (error) {
  if (errors.length) console.error(errors);
  throw error;
} finally {
  await browser?.close();
  server.close();
}
