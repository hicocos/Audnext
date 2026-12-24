import assert from "node:assert/strict";
import test from "node:test";
import { catalogQuery, linkToEntity, personTypes } from "../src/lib/catalog.ts";

const id = "30000000-0000-4000-8000-000000000001";

test("catalog browsing and search offer authors and narrators", () => {
  assert.deepEqual(personTypes.map((type) => type.kind), ["authors", "narrators"]);
  for (const person of personTypes) {
    const url = new URL(linkToEntity(person.field, id, "甲"), "https://example.test");
    const { params, sort } = catalogQuery(url.searchParams, new URLSearchParams());
    assert.equal(params.get(person.field), id);
    assert.equal(sort, "title");
  }
});

test("series links from a book still filter the shelf in volume order", () => {
  const url = new URL(linkToEntity("series_id", id, "第一辑"), "https://example.test");
  const { params, filters, sort } = catalogQuery(url.searchParams, new URLSearchParams());
  assert.equal(params.get("series_id"), id);
  assert.deepEqual(filters, [{ field: "series_id", label: "系列 · 第一辑" }]);
  assert.equal(sort, "volume");
  const ordinary = catalogQuery(new URLSearchParams("sort=volume"), new URLSearchParams());
  assert.equal(ordinary.sort, "title");
});
