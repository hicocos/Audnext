import test from "node:test";
import assert from "node:assert/strict";
import { positionCovers, uniqueBooks, wallRange } from "../src/lib/wall.ts";

test("封面墙从最短列续排，翻页时旧书的位置保持不变", () => {
  for (const width of [168, 288, 354, 550, 744, 840, 1200, 1440]) {
    for (const em of [14, 16, 20, 24]) {
      const wall = positionCovers(240, width, em);
      assert.deepEqual(wall.cells.slice(0, 36), positionCovers(36, width, em).cells);
      const bottoms = new Map();
      let previousTop = 0;
      for (const { top, left, height, width: tileWidth } of wall.cells) {
        assert.ok(top >= previousTop);
        assert.ok(top > (bottoms.get(left) ?? -1));
        assert.ok(left >= 0 && tileWidth > 0 && left + tileWidth < width + 0.001);
        assert.ok(top + height <= wall.height);
        bottoms.set(left, top + height);
        previousTop = top;
      }
      assert.equal(Math.max(...bottoms.values()), wall.height);
      assert.ok(bottoms.size <= 5 && bottoms.size >= 1);
    }
  }
  assert.equal(positionCovers(0, 320, 16).height, 0);
});

test("虚拟列表覆盖视窗和上下缓冲区，长书架只渲染附近的书", () => {
  const { cells, height, tallest } = positionCovers(3000, 1152, 16);
  for (const y of [-300, 0, 511, 13950, height / 2, height - 720, height]) {
    const [start, end] = wallRange(cells, tallest, y, 720);
    assert.ok(start >= 0 && end <= cells.length && end > start);
    assert.ok(end - start < 64);
    assert.ok(cells.slice(0, start).every((item) => item.top + item.height < y - 720));
    assert.ok(cells.slice(end).every((item) => item.top >= y + 1440));
  }
});

test("书目调整导致相邻页重叠时，每本书只展示一次", () => {
  const one = { item_id: "one", title: "第一本" };
  const two = { item_id: "two", title: "第二本" };
  assert.deepEqual(uniqueBooks([one, two, { ...two }, { ...one }]), [one, two]);
});
