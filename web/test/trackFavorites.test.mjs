import assert from "node:assert/strict";
import test from "node:test";
import { positionAt } from "../src/lib/position.ts";
import { favoriteTrackStart, trackLabel, withTrackFavorite } from "../src/lib/trackFavorites.ts";

const first = { track_id: "first", ordinal: 1, offset_ms: 0, duration_ms: 6000, label: "  开场 " };
const second = { track_id: "second", ordinal: 2, offset_ms: 6000, duration_ms: 3000, label: null };
const timeline = {
  media_version_id: "current",
  tracks: [first, second],
  chapters: [{ chapter_id: "chapter", start_ms: 0, end_ms: 9000, title: "跨轨" }],
  duration_ms: 9000,
};
const entry = { track: second, media_version_id: "current" };

test("favorites follow the audio across an embedded chapter and at the book end", () => {
  assert.equal(positionAt(timeline, 5999).track_id, "first");
  assert.equal(positionAt(timeline, 6000).track_id, "second");
  assert.equal(positionAt(timeline, 9000).track_id, "second");
  assert.equal(trackLabel(first), "开场");
  assert.equal(trackLabel(second), "第 2 集");
});

test("the selected track starts at its own verified book offset, including zero", () => {
  assert.equal(favoriteTrackStart(entry, timeline), 6000);
  assert.equal(favoriteTrackStart({ ...entry, track: first }, timeline), 0);
  assert.equal(favoriteTrackStart(entry, null), undefined);
  assert.equal(favoriteTrackStart(entry, { ...timeline, media_version_id: "other" }), undefined);
  assert.equal(favoriteTrackStart(entry, { ...timeline, tracks: [first] }), undefined);
  assert.equal(favoriteTrackStart(entry, { ...timeline, tracks: [second, first] }), undefined);
});

test("late writes only update the requested audio and edition, and retries cannot duplicate a heart", () => {
  const initial = { media_version_id: "current", track_ids: ["first"] };
  const save = { itemId: "a", version: "current", trackId: "second", saved: true };
  const both = withTrackFavorite(initial, save);
  assert.deepEqual(both.track_ids, ["first", "second"]);
  assert.deepEqual(initial.track_ids, ["first"]);
  assert.equal(withTrackFavorite(both, save), both);
  assert.equal(withTrackFavorite(initial, { ...save, version: "old" }), initial);
  const removed = withTrackFavorite(both, { ...save, trackId: "first", saved: false });
  assert.deepEqual(removed.track_ids, ["second"]);
  assert.equal(withTrackFavorite(removed, { ...save, trackId: "first", saved: false }), removed);
});
