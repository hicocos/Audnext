import assert from "node:assert/strict";
import test from "node:test";
import { appendBooks, currentKey, entryKey, episodeSelection, listGroups, listSize, matchesEpisode, nextPlayable, saveCollection } from "../src/lib/collections.ts";
import { listPlayback } from "../src/lib/listPlayback.ts";
import { favoriteChapter, favoritePosition } from "../src/lib/favoritePlayback.ts";

const tracks = Array.from({ length: 6 }, (_, i) => ({
  track_id: "track" + (i + 1), ordinal: i + 1, label: "段落" + (i + 1), offset_ms: i * 6000, duration_ms: 6000,
}));
const album = { item_id: "album", title: "专辑", timeline: { media_version_id: "new", tracks } };
const row = (ordinal) => ({ item_id: album.item_id, title: album.title, track: tracks[ordinal - 1],
  source_track_id: "source" + ordinal, media_version_id: "new", track_current: true });
const whole = { item_id: "other", title: "整本" };
const list = { name: "精选", collection_id: "list", revision: 6, track_count: 3,
  items: [row(1),row(3),row(5),whole] };

test("album search supports exact numbers, inclusive ranges, titles and disjoint selections", () => {
  const match = (q) => tracks.filter(t => matchesEpisode(t, q)).map(t => t.ordinal);
  assert.deepEqual(match("03"), [3]);
  assert.deepEqual(match("2 - 4"), [2, 3, 4]);
  assert.deepEqual(match("段落5"), [5]);
  assert.deepEqual(match("5-2"), []);
  assert.equal(episodeSelection([tracks[0], ...tracks.slice(2, 5)]), "第 1、3–5 集");
  assert.equal(episodeSelection([]), "整本专辑");
});

test("whole albums and selected tracks remain separate, with independent removal and group moves", async () => {
  assert.equal(listSize(list), "1 本 · 3 集");
  assert.deepEqual(listGroups(list.items).map(group => group.length), [3, 1]);
  assert.equal(listGroups([row(1), {item_id:"album"}, row(2)]).length, 3);
  assert.equal(entryKey(row(3)), "album/source3");
  assert.equal(currentKey(row(3)), "album/track3");
  const keys = list.items.map(entryKey).filter(id => id !== "album/source3");
  await saveCollection(async (_, method, body) => {
    assert.equal(method,"PUT");
    assert.deepEqual(body, { name: list.name, expected_revision: 6,
      entries: [], base_entries: [{item_id:"album",track_id:"source3"}] });
  }, list, keys);
});

test("append deduplicates both saved and remapped track ids and sends only the missing pair", async () => {
  const requests = [];
  const count = await appendBooks(async (url, method, body) => {
    if (!method) { assert.match(url,/include_tracks=true/); return {items:[list]}; }
    requests.push(body);
    return {revision:7};
  }, "list", ["album/source1", "album/track3", "album/track6", "album/track6"]);
  assert.equal(count,1);
  assert.deepEqual(requests, [{name:"精选", expected_revision:6, base_entries:[],entries:[{item_id:"album",track_id:"track6"}]}]);
});

test("playback stays on chosen audio and honors the boundary before a whole book", () => {
  const playing = listPlayback(list, row(3), album);
  assert.deepEqual(playing.order.list.keys, ["album/source1","album/source3","album/source5"]);
  assert.equal(playing.order.index,1);
  assert.equal(favoriteChapter(playing.order).start_ms,12000);
  assert.equal(favoritePosition(playing.order,18000),17999);
  assert.equal(nextPlayable(list.items,playing.key).track.ordinal,5);
  assert.equal(nextPlayable(list.items,"album/source5"),whole);
  assert.equal(listPlayback(list,whole,whole).order,undefined);
  assert.equal(nextPlayable(list.items,"album/removed"),undefined);
});

test("missing, replaced and unavailable tracks cannot become full album playback", () => {
  assert.throws(() => listPlayback(list,row(1),{...album,timeline:null}));
  assert.throws(() => listPlayback(list,{...row(1),track_current:false},album));
  assert.throws(() => listPlayback(list,{...row(1),preview:{playable:false}},album));
  assert.throws(() => listPlayback(list,row(6),album));
  assert.equal(nextPlayable([{...row(3), track_current:false},whole]),whole);
});
