import test from "node:test";
import assert from "node:assert/strict";
import { canBeRegistrationDefault, canInviteToGroup, groupChanges } from "../src/lib/grants.ts";

test("a custom group without libraries can be invited without changing the open registration default", () => {
  const group = { is_default: false, grants: [] };
  assert.equal(canInviteToGroup(group), true);
  assert.equal(canBeRegistrationDefault(group), false);
  assert.equal(canBeRegistrationDefault({ ...group, is_default: true }), true);
});

test("all of a group's library grants must be limited to reader access", () => {
  const read = { read: true, play: false };
  const listen = { read: true, play: true };
  const group = { is_default: false, grants: [read, listen] };
  assert.equal(canBeRegistrationDefault(group), true);
  assert.equal(canInviteToGroup(group), true);
  const vip = { ...group, grants: [read, { ...listen, download: true }] };
  assert.equal(canInviteToGroup(vip), true);
  assert.equal(canBeRegistrationDefault(vip), false);
  for (const key of ["edit", "publish", "manage"]) {
    const other = { ...group, grants: [read, { ...listen, [key]: true }] };
    assert.equal(canInviteToGroup(other), false);
    assert.equal(canBeRegistrationDefault(other), false);
  }
});

test("the confirmation describes effective changes without reporting reordered libraries", () => {
  const first = { library_id: "a", library_name: "First", read: true, play: true };
  const second = { library_id: "b", read: true };
  assert.deepEqual(groupChanges([first, second], [second, first]), []);
  assert.deepEqual(groupChanges([first], [{ ...first, download: true }]), [
    { id: "a", from: "浏览、收听", to: "浏览、收听、下载" },
  ]);
  assert.deepEqual(groupChanges([first], [second]), [
    { id: "a", from: "浏览、收听", to: "未授权" },
    { id: "b", from: "未授权", to: "浏览" },
  ]);
});
