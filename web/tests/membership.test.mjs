import test from "node:test";
import assert from "node:assert/strict";
import {
  affordableDays,
  maximumWeek,
  remainingRewards,
  renewalCost,
  presets,
} from "../src/lib/membership.ts";

test("按实际续期天数匹配优惠，折后向上取整", () => {
  const policy = { enabled: true, points_per_day: 2, rewards: presets[2].rewards };
  assert.equal(renewalCost(policy, 7), 13);
  assert.equal(renewalCost(policy, 30), 51);
  assert.equal(renewalCost(policy, 365), 548);
  assert.equal(renewalCost(policy, 31), 62);
  assert.equal(renewalCost({ ...policy, rewards: undefined }, 365), 730);
  assert.equal(renewalCost({ ...policy, points_per_day: 2147483647 }, 3650), 2147483647 * 3650);
});
test("每周只计一次连签加赠和一次听书加赠", () => {
  assert.deepEqual(
    presets.map((p) => maximumWeek(p.rewards)),
    [39, 57, 100],
  );
});

test("单次可续天数包括刚好够换的优惠方案", () => {
  const policy = { enabled: true, points_per_day: 15, rewards: presets[2].rewards };
  for (const [balance, days] of [
    [0, 0],
    [15, 1],
    [94, 6],
    [95, 7],
    [100, 7],
    [382, 25],
    [383, 30],
    [4107, 365],
    [999999, 3650],
  ]) {
    assert.equal(affordableDays(policy, balance), days);
  }
  assert.equal(affordableDays({ ...policy, enabled: false }, 95), 0);
});

test("今日待领包含第七次连签与本周第五次领奖，领取后不重复显示", () => {
  const p = {
    checked_in: false,
    streak: 13,
    listening_claimed: false,
    week: [1, 2, 4, 5],
    listened_ms: 3599999,
  };
  const rules = presets[2].rewards;
  assert.deepEqual(remainingRewards(rules, p), {
    checkin: 12,
    listening: 28,
    seconds: 1,
    streakBonus: 10,
    weekBonus: 20,
  });
  assert.deepEqual(
    remainingRewards(rules, { ...p, checked_in: true, listening_claimed: true, listened_ms: 3600000 }),
    { checkin: 0, listening: 0, seconds: 0, streakBonus: 0, weekBonus: 0 },
  );
});
