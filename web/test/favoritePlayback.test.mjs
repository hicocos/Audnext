import assert from "node:assert/strict";
import test from "node:test";
import { ApiError } from "../src/lib/api.ts";
import {
  favoriteChapter,
  favoriteDirectory,
  favoritePosition,
  loadFavoriteOrder,
  matchesFavorite,
  resolveFavorite,
} from "../src/lib/favoritePlayback.ts";

const signal = new AbortController().signal;
const site = { web_playback: true };
function row(id, ordinal) {
  const item = { item_id: id, title: id.toUpperCase(), availability: "available", media_version_id: "v" };
  const track = { track_id: id + ordinal, ordinal, offset_ms: (ordinal - 1) * 1000, duration_ms: 1000 };
  return { item, media_version_id: "v", playable: true, track };
}

const first = row("a", 1);
const third = row("a", 3);
const other = row("b", 1);
const timeline = {
  media_version_id: "v",
  tracks: [first.track, row("a", 2).track, third.track],
  chapters: [{ title: "全集", start_ms: 0, end_ms: 3000 }],
};
const a = { ...first.item, permissions: { play: true }, timeline };
const b = { ...other.item, permissions: { play: true }, timeline: { ...timeline, tracks: [other.track] } };
const page = (...items) => async () => ({ items });

test("play all includes every page in server order and de-duplicates by track, not ordinal", async () => {
  const rows = Array.from({ length: 100 }, (_, i) => row("a", i + 1));
  const paths = [];
  const load = async (path, method, _data, _key, received) => {
    assert.equal(method, "GET");
    assert.equal(received, signal);
    paths.push(path);
    return paths.length === 1 ? { items: rows, next_cursor: "x+y=" } : { items: [rows.at(-1), other] };
  };
  const order = await loadFavoriteOrder(load, signal, undefined, "b1");
  assert.deepEqual(paths, ["/me/track-favorites?limit=100", "/me/track-favorites?limit=100&cursor=x%2By%3D"]);
  assert.equal(order.entries.length, 101);
  assert.equal(order.index, 100);
  assert.equal(order.entries[0].track.track_id, "a1");
  assert.equal(order.entries[100].track.track_id, "b1");
});

test("album scope rejects unrelated, outdated and unavailable entries even when explicitly selected", async () => {
  const load = async (path) => {
    assert.equal(path, "/me/track-favorites?limit=100&item_id=a");
    return { items: [
      other, { ...first, media_version_id: "old" }, { ...first, playable: false },
      { ...first, item: { ...first.item, availability: "processing" } }, third,
    ] };
  };
  const order = await loadFavoriteOrder(load, signal, "a");
  assert.deepEqual(order.entries.map((e) => e.track.track_id), ["a3"]);
  await assert.rejects(loadFavoriteOrder(load, signal, "a", "a1"), /不可播放/);
  await assert.rejects(loadFavoriteOrder(page(), signal), /没有可播放/);
});

test("a repeated cursor or cancellation cannot start a partial queue", async () => {
  let count = 0;
  const loop = async () => ({ items: [first], next_cursor: ++count % 2 ? "x" : "y" });
  await assert.rejects(loadFavoriteOrder(loop, signal), /刷新/);
  assert.equal(count, 3);
  const pending = new AbortController();
  await assert.rejects(loadFavoriteOrder(async () => {
    pending.abort();
    return { items: [first] };
  }, pending.signal), { name: "AbortError" });
});

test("the player stays inside physical track boundaries while the directory uses queue time", async () => {
  const order = await loadFavoriteOrder(page(third, other, first), signal);
  assert.deepEqual(favoriteChapter(order), { chapter_id: "a3", title: "第 3 集", start_ms: 2000, end_ms: 3000 });
  assert.equal(favoritePosition(order, 0), 2000);
  assert.equal(favoritePosition(order, 2100), 2100);
  assert.equal(favoritePosition(order, 3000), 2999);
  assert.deepEqual(favoriteDirectory(order.entries).map((c) => [c.title, c.start_ms, c.end_ms]), [
    ["第 3 集 · A", 0, 1000], ["第 1 集 · B", 1000, 2000], ["第 1 集 · A", 2000, 3000],
  ]);
  assert.equal(matchesFavorite(order.entries[0], timeline), true);
  for (const change of [{ offset_ms: 1900 }, { duration_ms: 500 }, { track_id: "new" }]) {
    const tracks = [...timeline.tracks.slice(0, 2), { ...third.track, ...change }];
    assert.equal(matchesFavorite(order.entries[0], { ...timeline, tracks }), false);
  }
  assert.equal(matchesFavorite(order.entries[0], { ...timeline, media_version_id: "old" }), false);
});

test("advance checks membership once per album per switch and skips removed favorites in either direction", async () => {
  const order = await loadFavoriteOrder(page(first, third, other), signal);
  const paths = [];
  let savedA = [];
  const request = async (path) => {
    paths.push(path);
    if (path === "/items/b") return b;
    if (path === "/me/track-favorites/a") return { media_version_id: "v", track_ids: savedA };
    if (path === "/me/track-favorites/b") return { media_version_id: "v", track_ids: ["b1"] };
    assert.fail(path);
  };
  const next = await resolveFavorite(request, signal, site, order, 1, a);
  assert.equal(next.order.index, 2);
  assert.deepEqual(paths, ["/me/track-favorites/a", "/me/track-favorites/b", "/items/b"]);
  assert.equal(await resolveFavorite(request, signal, site, order, 1, a, true), null);
  savedA = ["a1"];
  const previous = await resolveFavorite(request, signal, site, { ...order, index: 1 }, -1, a);
  assert.equal(previous.order.index, 0);
  assert.equal(previous.detail, a);
});

test("permission loss, media updates and transient failures never fall back to ordinary playback", async () => {
  const order = await loadFavoriteOrder(page(first), signal);
  const saved = async () => ({ media_version_id: "v", track_ids: ["a1"] });
  for (const code of [403, 404, 410, 500]) {
    const reject = async () => { throw new ApiError(code, "error", "unavailable", 0); };
    const pending = resolveFavorite(reject, signal, site, order, 1, a);
    if (code === 500) await assert.rejects(pending, /unavailable/);
    else assert.equal(await pending, null);
  }
  const blocked = { ...a, permissions: { play: false } };
  assert.equal(await resolveFavorite(saved, signal, site, order, 1, blocked), null);
  const stale = async () => ({ media_version_id: "old", track_ids: ["a1"] });
  assert.equal(await resolveFavorite(stale, signal, site, order, 1, a), null);
});
