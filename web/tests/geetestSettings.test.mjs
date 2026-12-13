import test from "node:test";
import assert from "node:assert/strict";
import { availableScenes, credentialProblem, toggleAll, scenes, modes } from "../src/lib/geetestSettings.ts";

const id = "ad17".repeat(8);
const provider = { captcha_id: id, verified: false };

test("旧版服务未提供的签到场景不显示，批量开关也不写入", () => {
  const policy = { login: "slide", invite: null, join: null, registration_code: null, recover: null, avatar: null };
  assert.equal(availableScenes(policy).length, 6);
  for (const on of [true, false]) {
    const updated = toggleAll(policy, on);
    assert.deepEqual(Object.keys(updated), Object.keys(policy));
    assert.equal(updated.login, on ? "slide" : null);
    assert.equal(updated.avatar, on ? "smart" : null);
  }
});

test("沿用同一 ID 才可以保留已保存的密钥", () => {
  assert.equal(credentialProblem(provider, id, ""), "");
  assert.match(credentialProblem(provider, "c".repeat(32), ""), /填写/);
  assert.match(credentialProblem(null, id, ""), /填写/);
  assert.match(credentialProblem(null, "1234", "s".repeat(32)), /32 位/);
  assert.match(credentialProblem(provider, id, "bad key"), /密钥/);
  assert.equal(credentialProblem(null, id, "s".repeat(32)), "");
});

test("每个场景可选三种极验方法，全部开启保留已有选择", () => {
  assert.deepEqual(
    modes.map((m) => m.label),
    ["极验 · 智能验证", "极验 · 滑动验证", "极验 · 无感验证"],
  );
  const selected = Object.fromEntries(scenes.map(({ id }) => [id, null]));
  selected.avatar = "slide";
  selected.login = "invisible";
  const result = toggleAll(selected, true);
  assert.equal(result.avatar, "slide");
  assert.equal(result.login, "invisible");
  assert.equal(result.recover, "smart");
  assert.equal(result.checkin, "smart");
  assert.equal(selected.recover, null);
  assert.deepEqual(Object.values(toggleAll(result, false)), Array(scenes.length).fill(null));
});
