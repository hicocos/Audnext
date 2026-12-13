import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { attachments, canVerify, readTrack, trackName } from "../src/lib/downloads.ts";

const item = "11111111-1111-4111-8111-111111111111";
const version = "22222222-2222-4222-8222-222222222222";
const track = "33333333-3333-4333-8333-333333333333";
const sample = new Uint8Array([0x49, 0x44, 0x33, 2, 0, 0, 0, 0, 0, 0]);
const manifest = {
  url: "/api/v1/media/" + version + "/downloads/" + track,
  content_type: "audio/mpeg",
  resource_id: track,
  length_bytes: sample.length,
  sha256: createHash("sha256").update(sample).digest("hex"),
};
function resolve(file) {
  return attachments({ item_id: item, media_version_id: version, files: [file] }, item, version)[0];
}
function response(data) {
  return new Response(
    new ReadableStream({
      start(controller) {
        controller.enqueue(data.slice(0, 3));
        controller.enqueue(data.slice(3));
        controller.close();
      },
    }),
  );
}

test("只在上限内缓冲可核验的音频，拒绝无效大小和格式", () => {
  const file = resolve(manifest);
  assert.equal(canVerify(file), true);
  assert.equal(canVerify({ ...file, bytes: 16 * 1024 ** 2 + 1 }), false);
  assert.equal(canVerify(resolve({ url: manifest.url })), false);
  for (const change of [
    { resource_id: item },
    { sha256: "oops" },
    { length_bytes: 0 },
    { length_bytes: Infinity },
    { length_bytes: -42 },
    { content_type: "text/html" },
  ]) {
    assert.throws(() => resolve({ ...manifest, ...change }));
  }
  assert.equal(trackName("红楼梦", 0, file.type), "红楼梦 - 第01轨.mp3");
  assert.equal(trackName("../\u202e海:上?", 101, "audio/mp4"), "海上 - 第102轨.m4a");
  assert.equal(trackName("资料", 0, "text/html"), "");
});

test("进度条按实收字节更新，校验后的文件与原始轨道相同", async () => {
  const states = [];
  const result = await readTrack(
    response(sample),
    resolve(manifest),
    (state) => states.push(state),
    new AbortController().signal,
  );
  assert.deepEqual(states, [
    { phase: "transfer", percent: 30 },
    { phase: "transfer", percent: 100 },
    { phase: "verify" },
  ]);
  assert.equal(result.type, "audio/mpeg");
  assert.deepEqual(new Uint8Array(await result.arrayBuffer()), sample);
});

test("下载中断、超出声明长度、校验不通过和取消都不得交付文件", async () => {
  const file = resolve(manifest);
  const controller = new AbortController();
  const work = (data) => readTrack(response(data), file, () => {}, controller.signal);
  await assert.rejects(work(sample.slice(0, 8)), /不完整/);
  await assert.rejects(work(new Uint8Array([...sample, 0])), /大小/);
  await assert.rejects(work(new Uint8Array(sample.length)), /校验失败/);
  await assert.rejects(
    readTrack(response(sample), file, () => controller.abort(), controller.signal),
    { name: "AbortError" },
  );
});
