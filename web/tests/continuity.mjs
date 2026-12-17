import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const sessions = "**/api/v1/playback/sessions";
const targets = sessions + "/*/playback*";
const control = (page, name) =>
  page.getByRole("dialog", { name: "播放器" }).getByRole("button", { name, exact: true });

async function observe(page) {
  const events = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/sync/batches")) events.push(...request.postDataJSON().events);
  });
  await page.addInitScript(() => {
    window.players = [];
    window.starts = 0;
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () {
      if (!window.players.includes(this)) window.players.push(this);
      window.starts++;
      return play.call(this);
    };
  });
  return events;
}

async function expectSecondTrack(page) {
  await page.waitForFunction(
    () =>
      document.querySelector(".playing-byline")?.textContent.includes("音轨 2") &&
      Number(document.querySelector('dialog input[aria-label="播放进度"]')?.value) > 150 &&
      !window.players.at(-1).paused,
  );
  assert.equal(await page.evaluate(() => window.players.length), 1, "换集应保留同一个音频元素");
}

// The server commits a selection, but the reply is lost. Both the automatic
// retry and the reader's retry must address track 2 with the same key.
export async function testBoundaryRetry(page, url) {
  const events = await observe(page);
  const keys = [];
  const positions = [];
  let disconnected = true;
  await page.route(sessions, async (route) => {
    const response = await route.fetch();
    const data = await response.json();
    await route.fulfill({ response, json: { ...data, resources: data.resources.slice(0, 1) } });
  });
  await page.route(targets, async (route) => {
    keys.push(route.request().headers()["idempotency-key"]);
    positions.push(route.request().postDataJSON().position.book_ms);
    if (!disconnected) return route.continue();
    if (keys.length === 1) await route.fetch();
    await route.abort();
  });
  await page.goto(url);
  await page.getByRole("button", { name: "从 0:07 收听" }).click();
  const retry = control(page, "重试播放");
  await retry.waitFor();
  assert.equal(positions.length, 2);
  // The first manual attempt is still offline. Pressing play again must
  // never restart the spent source, even after multiple failed selections.
  await retry.click();
  await retry.waitFor();
  assert.equal(positions.length, 4);
  assert.equal(await page.evaluate(() => window.starts), 1);
  assert.match(await page.locator(".playing-byline").innerText(), /音轨 2/);
  disconnected = false;
  await retry.click();
  await expectSecondTrack(page);
  assert.deepEqual(positions, Array(5).fill(8000));
  assert(keys[0] && new Set(keys).size === 1);
  assert(!events.some((event) => event.action === "pause" || event.position.book_ms < 7000));
  await control(page, "结束播放").click();
  console.log("✓ 自动切集应答丢失，自动和手动重试保留目标、请求键及原有音频元素");
}

// Generate a tiny fMP4 fixture only on test hosts with FFmpeg and AAC MSE.
// The PCM retry test above also runs on hosts without these codecs.
function fragments() {
  const dir = mkdtempSync(join(tmpdir(), "audnext-hls-"));
  try {
    const out = spawnSync(
      "ffmpeg",
      [
        "-nostdin",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=330:sample_rate=48000:duration=8",
        "-c:a",
        "aac",
        "-b:a",
        "64k",
        "-f",
        "hls",
        "-hls_segment_type",
        "fmp4",
        "-hls_time",
        "2",
        "-hls_list_size",
        "0",
        "test.m3u8",
      ],
      { cwd: dir },
    );
    if (out.error?.code === "ENOENT") return;
    assert.equal(out.status, 0, String(out.stderr));
    const objects = new Map();
    const list = readFileSync(join(dir, "test.m3u8"), "utf8").replace(/init\.mp4|test\d+\.m4s/g, (file) => {
      const id = randomUUID();
      objects.set(id, readFileSync(join(dir, file)));
      return id;
    });
    return { objects, list };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

export async function testStreamContinuation(page, url, drain = false) {
  const mse = await page.evaluate(() =>
    globalThis.MediaSource?.isTypeSupported('audio/mp4; codecs="mp4a.40.2"'),
  );
  const fixture = mse && fragments();
  if (!fixture) {
    console.log("跳过转码连播测试，当前环境缺少 FFmpeg 或 AAC MediaSource 支持");
    return;
  }
  const events = await observe(page);
  let next;
  const keys = [];
  const manifests = new Map();
  const ready = (description) => {
    const start = description.position.book_ms < 8000 ? 0 : 8000;
    const base = "/api/v1/media/" + description.timeline.media_version_id;
    const path = base + "/manifests/" + randomUUID();
    manifests.set(
      path,
      fixture.list.replace(/[0-9a-f-]{36}/g, (id) => base + "/segments/" + id),
    );
    return {
      ...description,
      mode: "transcode",
      resources: [
        { kind: "manifests", track_id: null, time_origin_ms: start, window_end_ms: start + 8000, url: path },
      ],
    };
  };
  await page.route(sessions, async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, json: ready(await response.json()) });
  });
  await page.route(targets, async (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: next });
    keys.push(route.request().headers()["idempotency-key"]);
    if (!next) {
      next = ready(await (await route.fetch()).json());
      if (!drain) return route.abort();
    }
    await route.fulfill({
      json: { ...next, state: "preparing", resources: undefined, retry_after_seconds: 1 },
    });
  });
  await page.route("**/api/v1/media/*/manifests/*", (route) =>
    route.fulfill({
      contentType: "application/vnd.apple.mpegurl",
      body: manifests.get(new URL(route.request().url()).pathname),
    }),
  );
  const firstSegment = fixture.list.match(/#EXTINF:.*\r?\n([0-9a-f-]{36})/)?.[1];
  let dropped = 0;
  await page.route("**/api/v1/media/*/segments/*", (route) => {
    const id = route.request().url().split("/").at(-1);
    // The old window is complete before the next target is requested.
    // Lose both attempts to read the following window's first audio bytes.
    if (drain && next && id === firstSegment && dropped < 2) {
      dropped++;
      return route.abort();
    }
    return route.fulfill({ contentType: "audio/mp4", body: fixture.objects.get(id) });
  });
  await page.goto(url);
  await page.getByRole("button", { name: "从 0:01 收听" }).click();
  await control(page, "暂停").waitFor();
  await control(page, "1×").click();
  await control(page, "1.5×").click();
  await expectSecondTrack(page);
  assert.equal(next.position.book_ms, 8000);
  assert.equal(keys.length, 2);
  if (drain) {
    assert.equal(dropped, 2);
    assert(
      events.some((event) => event.position.book_ms === 8000),
      "应先播完缓存的上一集",
    );
    assert.equal(await page.evaluate(() => window.starts), 2);
  } else {
    assert(keys[0] && keys[0] === keys[1]);
    assert.equal(await page.evaluate(() => window.starts), 1, "转码换集不应再次调用 play()");
  }
  assert.equal(await page.evaluate(() => window.players[0].playbackRate), 1.5);
  assert(!events.some((event) => event.action === "pause" || event.position.book_ms < 1000));
  await control(page, "暂停").click();
  await control(page, "播放").waitFor();
  await control(page, "结束播放").click();
  console.log(
    drain
      ? "✓ 下一集首段读取失败时先播完缓存，再从正确的集首重连"
      : "✓ 转码音频在 1.5 倍速下丢失一次切集响应后仍能连续播放",
  );
}

export function testBufferedBoundary(page, url) {
  return testStreamContinuation(page, url, true);
}
