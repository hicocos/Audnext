import test from "node:test";
import assert from "node:assert/strict";
import {
  axisScale,
  durationValue,
  inventory,
  listeningCsv,
  periodChange,
  percentUsed,
  queueCounts,
  tickIndices,
} from "../src/lib/overview.ts";

test("总览按互斥状态计算馆藏，异常不重复计入总数", () => {
  const parts = inventory({ total: 25, playable: 12, without_audio: 6, hidden: 5, playback_unavailable: 2 });
  assert.deepEqual(
    parts.map(({ count }) => count),
    [12, 6, 2, 5],
  );
  assert.equal(
    parts.reduce((sum, item) => sum + item.count, 0),
    25,
  );
  assert.equal(percentUsed({ state: "measured", total_bytes: 100, available_bytes: 9 }), 91);
  assert.equal(percentUsed({ state: "unknown", total_bytes: 100, available_bytes: 0 }), null);
  assert.equal(percentUsed({ state: "measured", total_bytes: 0, available_bytes: 0 }), null);
  assert.deepEqual(
    queueCounts([
      { state: "retry_wait", count: 1 },
      { state: "queued", count: 2 },
      { state: "cancel_requested", count: 1 },
      { state: "running", count: 1 },
      { state: "failed", count: 4 },
      { state: "succeeded", count: 9 },
    ]),
    { active: 2, waiting: 3, failed: 4 },
  );
});

test("收听趋势午夜单点与月视图都包含首尾，人数和本数的刻度取整数", () => {
  assert.deepEqual(tickIndices(0, 4), []);
  assert.deepEqual(tickIndices(1, 4), [0]);
  assert.deepEqual(tickIndices(3, 4), [0, 1, 2]);
  assert.deepEqual(tickIndices(30, 4), [0, 10, 19, 29]);
  for (const metric of ["listened_ms", "listeners", "books"]) {
    for (const max of [0, 1, 5, 500, 60_000, 3_654_000, 9_000_000]) {
      const scale = axisScale(metric, max);
      assert(scale.max >= max && scale.max > 0);
      if (metric !== "listened_ms") assert(Number.isInteger(scale.step));
    }
  }
  assert.deepEqual(durationValue(0), { value: "0", unit: "分钟" });
  assert.deepEqual(durationValue(1500), { value: "1.5", unit: "秒" });
  assert.deepEqual(durationValue(5_400_000), { value: "1.5", unit: "小时" });
});

test("上期同期为零时显示新增，极小差额保留方向", () => {
  assert.deepEqual(periodChange(0, 0), { text: "持平", direction: "flat" });
  assert.deepEqual(periodChange(10, 0), { text: "新增", direction: "up" });
  assert.deepEqual(periodChange(0, 24), { text: "100%", direction: "down" });
  assert.deepEqual(periodChange(4, 3), { text: "33.3%", direction: "up" });
  assert.deepEqual(periodChange(20000, 20001), { text: "<0.1%", direction: "down" });
});

test("明细下载使用本地日期，跨年并去重，不包含书名与账号", () => {
  const point = { listeners: 1, books: 1, listened_ms: 4500 };
  const report = {
    days: 7,
    time_zone: "Asia/Shanghai",
    start_date: "2025-12-31",
    totals: { ...point, listened_ms: 9000 },
    series: [point, point],
    top: [{ title: "=123" }],
    previous: point,
  };
  const text = listeningCsv(report);
  assert.match(text, /^\ufeff日期与时段/);
  assert.match(text, /2026-01-01,Asia\/Shanghai,4.5,1,1/);
  assert.match(text, /本期合计.*Asia\/Shanghai,9,1,1/);
  assert.doesNotMatch(text, /=123/);
  assert.match(listeningCsv({ ...report, days: 1 }), /2025-12-31 01:00/);
  const pair = { ...report, start_date: "2026-01-01", previous_series: [point, point] };
  assert.match(listeningCsv(pair), /2025-12-25,Asia\/Shanghai,4.5,1,1,上期/);
  assert.match(listeningCsv({ ...pair, days: 1 }), /2025-12-31 01:00,Asia\/Shanghai,4.5,1,1,上期/);
  assert.doesNotMatch(listeningCsv({ ...pair, time_zone: "=BAD()" }), /=BAD/);
});
