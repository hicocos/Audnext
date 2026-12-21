import assert from "node:assert/strict";
import test from "node:test";
import { chapterStart, crossedSkip, requestSkipSettings, validSkipSeconds } from "../src/lib/chapterSkip.ts";
import { positionAt } from "../src/lib/position.ts";
import { sections } from "../src/lib/books.ts";

const rule = { item_id: "album", revision: 1, intro_seconds: 3, outro_seconds: 2 };
const chapters = [
  { start_ms: 0, end_ms: 20_000 },
  { start_ms: 20_000, end_ms: 46_000 },
  { start_ms: 46_000, end_ms: 51_000 },
];

test("only chapter starts skip an intro, and a short chapter stays intact", () => {
  assert.equal(chapterStart(chapters, 0, rule), 3000);
  assert.equal(chapterStart(chapters, 20_000, rule), 23_000);
  assert.equal(chapterStart(chapters, 20_100, rule), 20_100);
  assert.equal(chapterStart(chapters, 46_000, rule), 46_000);
  assert.equal(crossedSkip(chapters, 48_990, 49_025, rule), undefined);
  assert.equal(chapterStart(chapters, 0), 0);
});

test("one seek crosses both sides of a boundary, including embedded chapters", () => {
  assert.deepEqual(crossedSkip(chapters, 17_955, 18_120, rule), { boundary: 20_000, target: 23_000 });
  assert.deepEqual(crossedSkip(chapters, 19_990, 20_130, rule), { boundary: 20_000, target: 23_000 });
  assert.deepEqual(crossedSkip(chapters, 43_970, 44_000, rule), { boundary: 46_000, target: 46_000 });
  assert.equal(crossedSkip(chapters, 19_990, 23_150, rule), undefined);
});

test("manual seeks, unmarked gaps, short chapters and the end cannot cause a loop", () => {
  assert.equal(crossedSkip(chapters, 20_002, 20_522, rule), undefined);
  assert.equal(crossedSkip(chapters, 18_600, 19_000, rule), undefined);
  assert.equal(crossedSkip(chapters, 20_000, 1, rule), undefined);
  assert.equal(crossedSkip([chapters[0]], 19_980, 20_450, rule), undefined);
  assert.equal(chapterStart(chapters, 51_000, rule), 51_000);
});

test("track fallback uses book time, even when there is no next track", () => {
  const timeline = {
    media_version_id: "version",
    chapters: [],
    duration_ms: 28_024,
    tracks: [
      { track_id: "a", offset_ms: 0, duration_ms: 13_024 },
      { track_id: "b", offset_ms: 13_024, duration_ms: 15_000 },
    ],
  };
  const tracks = sections(timeline);
  const next = crossedSkip(tracks, 10_850, 11_025, rule);
  assert.equal(positionAt(timeline, next.target).track_ms, 3000);
  assert.equal(crossedSkip(tracks, 25_700, 26_100, rule).target, timeline.duration_ms);
});

test("only valid server responses for the requested album can become active", async () => {
  for (const value of [0, 1, 180]) assert.equal(validSkipSeconds(value), true);
  for (const value of [null, "30", -1, 0.5, 181, NaN]) assert.equal(validSkipSeconds(value), false);
  assert.deepEqual(await requestSkipSettings(async () => rule, "album"), rule);
  for (const invalid of [
    { item_id: "other" },
    { revision: -1 },
    { intro_seconds: 195 },
    { outro_seconds: null },
  ]) {
    await assert.rejects(requestSkipSettings(async () => ({ ...rule, ...invalid }), "album"));
  }
});

test("a write requires confirmation of the exact new revision and both values", async () => {
  const change = { expected_revision: 0, intro_seconds: 3, outro_seconds: 2 };
  const send = (result) => requestSkipSettings(async () => result, "album", undefined, change, "key");
  assert.deepEqual(await send(rule), rule);
  await assert.rejects(send({ ...rule, revision: 0 }));
  await assert.rejects(send({ ...rule, intro_seconds: 0 }));
  await assert.rejects(send({ ...rule, outro_seconds: 0 }));
});
