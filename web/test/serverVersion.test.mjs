import assert from "node:assert/strict";
import test from "node:test";
import { checkAge, versionLabel } from "../src/lib/serverVersion.ts";

test("version status distinguishes a new release, a local build and a failed check", () => {
  assert.equal(versionLabel("update_available", "0.2.10"), "发现新版本 v0.2.10");
  assert.equal(versionLabel("up_to_date"), "已是最新");
  assert.equal(versionLabel("ahead"), "领先于最新正式版");
  assert.equal(versionLabel("checking"), "正在检查更新");
  assert.equal(versionLabel("unavailable", "0.2.10"), "暂时无法检查更新");
});

test("check time is relative within a day and falls back to the date for clock skew", () => {
  const at = "2026-12-22T08:00:00+08:00";
  const now = Date.parse("2026-12-22T00:00:00Z");
  const after = (minutes) => checkAge(at, now + minutes * 60_000);
  assert.equal(after(0), "刚刚");
  assert.equal(after(10), "10 分钟前");
  assert.equal(after(60), "1 小时前");
  assert.equal(after(719), "11 小时前");
  assert.equal(after(24 * 60), null);
  assert.equal(after(-30), null);
  assert.equal(checkAge("bad time", now), null);
});
