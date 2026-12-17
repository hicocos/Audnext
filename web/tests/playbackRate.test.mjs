import assert from "node:assert/strict";
import test from "node:test";
import { formatPlaybackRate, readPlaybackRate } from "../src/lib/playbackRate.ts";

test("0.5 到 3 倍速的 51 个刻度精确回读，整数保留一位小数", (t) => {
  globalThis.localStorage = { getItem: (key) => key };
  t.after(() => {
    delete globalThis.localStorage;
  });
  for (let tick = 10; tick <= 60; tick++) {
    const rate = tick / 20;
    const text = formatPlaybackRate(rate);
    assert.match(text, /^\d\.\d(?:5)?$/);
    assert.equal(readPlaybackRate(text), rate);
  }
  assert.equal(readPlaybackRate("1.749999"), 1.75);
  for (const key of ["", "abc", "-1", "0.45", "3.05", "Infinity"]) assert.equal(readPlaybackRate(key), 1);
  globalThis.localStorage.getItem = () => {
    throw new Error("Blocked");
  };
  assert.equal(readPlaybackRate("value"), 1);
});
