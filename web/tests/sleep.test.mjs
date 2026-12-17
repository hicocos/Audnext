import assert from "node:assert/strict";
import test from "node:test";
import { sections } from "../src/lib/books.ts";
import { episodeTimer, readSleepPlan, sleepLabel, validMinutes } from "../src/lib/sleep.ts";

const chapters = Array.from({ length: 6 }, (_, i) => ({ start_ms: i * 1000, end_ms: (i + 1) * 1000 }));
const episodes = (count) => ({ mode: "episodes", count });

test("按集数定时从正在播放的一集算起，准确识别交界点并在书尾停止", () => {
  for (const count of [1, 2, 3, 5]) {
    const plan = episodes(count);
    assert.equal(episodeTimer(plan, chapters, 999, 6000).endMs, count * 1000);
    assert.equal(episodeTimer(plan, chapters, 1000, 6000).endMs, (count + 1) * 1000);
  }
  const capped = episodeTimer(episodes(3), chapters, 4100, 6000);
  assert.equal(capped.endMs, 6000);
  assert.equal(sleepLabel(capped), "本书播完后暂停");
  assert.equal(sleepLabel(episodeTimer(episodes(2), chapters, 2100, 6000)), "播完第 4 集后暂停");
});

test("没有章节时按音轨计数，片头、章节间隙和嵌套标记不会造成提前暂停", () => {
  const tracks = chapters.map((c) => ({ offset_ms: c.start_ms, duration_ms: 1000 }));
  const fallback = sections({ tracks, chapters: [] });
  assert.equal(episodeTimer(episodes(2), fallback, 1100, 6000).endMs, 3000);
  const uneven = [
    { start_ms: 50, end_ms: 600 },
    { start_ms: 80, end_ms: 150 },
    { start_ms: 120, end_ms: 600 },
    { start_ms: 800, end_ms: 1500 },
  ];
  assert.equal(episodeTimer(episodes(1), uneven, 0, 2000).endMs, 600);
  assert.equal(episodeTimer(episodes(2), uneven, 130, 2000).endMs, 1500);
  assert.equal(episodeTimer(episodes(1), uneven, 700, 2000).endMs, 1500);
  assert.equal(episodeTimer(episodes(1), uneven, 1550, 2000).endMs, 2000);
  const plan = { mode: "time", minutes: 30, finishEpisode: true };
  assert.equal(episodeTimer(plan, uneven, 900, 1200).endMs, 1200);
});

test("只恢复有效的上次定时选项，丢弃旧书坐标、过期时间和损坏的数据", (t) => {
  const plan = { mode: "time", minutes: 35, finishEpisode: true };
  const store = new Map([
    ["a", JSON.stringify({ ...plan, deadline: 1 })],
    ["b", JSON.stringify({ ...episodes(3), endMs: 500 })],
    ["c", JSON.stringify(episodes(4))],
    ["d", JSON.stringify({ ...plan, minutes: 361 })],
    ["e", "{"],
  ]);
  globalThis.localStorage = { getItem: (key) => store.get(key) };
  t.after(() => {
    delete globalThis.localStorage;
  });
  assert.deepEqual(readSleepPlan("a"), plan);
  assert.deepEqual(readSleepPlan("b"), episodes(3));
  for (const key of ["c", "d", "e", "unknown"]) assert.equal(readSleepPlan(key), null);
  for (const value of [1, 35, 360]) assert(validMinutes(value));
  for (const value of ["30", 0, -1, 0.9, 30.2, 361, Infinity, NaN]) assert(!validMinutes(value));
});
