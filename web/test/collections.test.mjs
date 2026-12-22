import assert from "node:assert/strict";
import test from "node:test";
import { appendBook, isNamedList, nextPlayable, saveCollection } from "../src/lib/collections.ts";

const reserved = "00000000-0000-0000-0000-000000000000";
const legacy = { collection_id: reserved, name: null, revision: 7, items: [{ item_id: "a" }] };
const list = { ...legacy, collection_id: "9c1ba886-c7b0-4794-bdec-46f52ff71102", name: "待听" };

test("old servers can return the unnamed entry before the reader's lists", () => {
  assert.deepEqual([legacy, list, { ...legacy, name: "旧数据" }, { ...list, name: null }].filter(isNamedList), [list]);
  assert.deepEqual([legacy].filter(isNamedList), []);
});

test("adding a book never writes the reserved collection returned by an older server", async () => {
  const methods = [];
  await assert.rejects(appendBook(async (_path, method) => {
    methods.push(method ?? "GET");
    return { items: [legacy] };
  }, reserved, "b"), /书单已删除/);
  assert.deepEqual(methods, ["GET"]);
});

test("named lists retain revisioned edits, member order and playback rules", async () => {
  const edited = { ...list, items: [{ item_id: "a" }, { item_id: "b" }, { item_id: "c" }] };
  await saveCollection(async (url, method, data) => {
    assert.equal(url, "/me/collections/" + list.collection_id);
    assert.equal(method, "PUT");
    assert.deepEqual(data, {
      name: "待听", expected_revision: 7, base_item_ids: ["a", "b"], item_ids: ["b", "a"],
    });
    return { revision: 8 };
  }, edited, ["b", "a", "c"]);
  const rows = [edited.items[0], { ...edited.items[1], preview: { playable: false } }, edited.items[2]];
  assert.equal(nextPlayable(rows)?.item_id, "a");
  assert.equal(nextPlayable(rows, "a")?.item_id, "c");
  assert.equal(nextPlayable(rows, "c"), undefined);
  assert.equal(nextPlayable(rows, "removed"), undefined);
});
