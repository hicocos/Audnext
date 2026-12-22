import test from "node:test";
import assert from "node:assert/strict";
import {
  displayCode,
  finishBatch,
  grantLabel,
  inviteLink,
  maskedCode,
  receiveCodes,
  renewalValue,
  supports,
  targetLabel,
} from "../src/lib/invitations.ts";
import { INVITE_CODE_RE, normalizeInvite } from "../src/lib/format.ts";

const origin = "https://example.test";
const invite = "2345ABCDEFGH";
const renewal = "R-" + invite;

test("grouped and lowercase R- codes are accepted only for renewal", () => {
  assert.equal(renewalValue(" r-2345-aBcD EFgh "), renewal);
  assert.equal(displayCode(renewal, "renewal"), "R-2345-ABCD-EFGH");
  assert.equal(displayCode(invite, "invite"), "2345-ABCD-EFGH");
  assert.equal(INVITE_CODE_RE.test(normalizeInvite("R-2345-ABCD-EFGH", origin)), false);
  for (const raw of [
    invite,
    "R-" + invite.slice(1),
    renewal + "J",
    "R-0IO1-ABCD-EFGH",
    inviteLink(invite, origin),
  ]) {
    assert.equal(renewalValue(raw), "");
  }
});

test("invitation links preserve old codes and only normalize same-site fragments", () => {
  for (const code of ["23456ABCDE", invite, "abc_def-GH" + "Q".repeat(33)]) {
    assert.equal(normalizeInvite(inviteLink(code, origin), origin), code);
    assert.equal(INVITE_CODE_RE.test(code), true);
    assert.equal(renewalValue(code), "");
  }
  const other = inviteLink(invite, "https://other.test");
  assert.equal(normalizeInvite(other, origin), other);
  assert.equal(normalizeInvite("2345-abcd-efgh", origin), invite);
});

test("labels distinguish permanent grants, restricted accounts and unrecoverable codes", () => {
  assert.equal(grantLabel({ kind: "renewal", membership_days: null }), "转为长期会员");
  assert.equal(grantLabel({ kind: "invite", membership_days: 7 }), "7 天");
  assert.equal(targetLabel({ kind: "renewal", target: null, restricted: true }), "指定账号已注销");
  assert.equal(maskedCode({ kind: "renewal", code_id: "1234567890", suffix: null }), "历史码 · 12345678");
  assert.equal(maskedCode({ kind: "renewal", suffix: "EFGH" }), "R-••••-••••-EFGH");
});

test("only unused codes can be deleted and only paused codes can be enabled", () => {
  for (const status of ["active", "disabled", "used", "expired", "revoked"]) {
    const row = { status, pending: false, uses: 1 };
    assert.equal(supports(row, "delete"), false);
    assert.equal(supports({ ...row, uses: 0 }, "delete"), true);
    assert.equal(supports(row, "disable"), status === "active");
    assert.equal(supports(row, "enable"), status === "disabled");
    assert.equal(supports(row, "revoke"), ["active", "disabled"].includes(status));
    for (const action of ["enable", "disable", "revoke", "delete"]) {
      assert.equal(supports({ ...row, pending: true, uses: 0 }, action), false);
    }
  }
});

const batch = { batch_id: "batch", generated: 200, quantity: 405 };
const signal = new AbortController().signal;
test("resuming issuance consumes the recorded offset and stops at the exact quantity", async () => {
  const offsets = [],
    updates = [];
  const request = async (url, method, body, key, current) => {
    assert.equal(url, "/admin/codes/batches/batch/generate");
    assert.equal(method, "POST");
    assert.equal(current, signal);
    offsets.push(body.offset);
    return { ...batch, generated: Math.min(batch.quantity, body.offset + 200) };
  };
  const next = await finishBatch(request, batch, signal, (v) => updates.push(v.generated));
  assert.deepEqual(offsets, [200, 400]);
  assert.deepEqual(updates, [400, 405]);
  assert.equal(await finishBatch(assert.fail, next, signal, assert.fail), next);
});

test("inconsistent progress, switched batches and cancelled jobs never request another page", async () => {
  for (const patch of [
    {},
    { generated: 199 },
    { generated: 406 },
    { generated: NaN },
    { generated: 400, quantity: 407 },
    { generated: 400, batch_id: "other" },
  ]) {
    await assert.rejects(
      finishBatch(async () => ({ ...batch, ...patch }), batch, signal, assert.fail),
      /生成进度异常/,
    );
  }
  const abort = new AbortController();
  await assert.rejects(
    finishBatch(
      async () => {
        abort.abort();
        return { ...batch, generated: 400 };
      },
      batch,
      abort.signal,
      assert.fail,
    ),
    { name: "AbortError" },
  );
});
const selection = { kind: "renewal", batch_id: "batch" };
const first = { code_id: "a", code: renewal };
const second = { code_id: "b", code: "R-" + invite.split("").reverse().join("") };
test("batch export preserves order and stops at a null cursor", async () => {
  const list = await receiveCodes(
    async (url, method, body) => {
      assert.equal(url, "/admin/codes/reveal");
      assert.equal(method, "POST");
      assert.equal(body.batch_id, "batch");
      if (body.after === undefined) return { items: [first], next_after: 8 };
      assert.equal(body.after, 8);
      return { items: [second], next_after: null };
    },
    selection,
    signal,
  );
  assert.deepEqual(list, [first, second]);
});
test("empty, stale and repeated results cannot reach the clipboard", async () => {
  for (const page of [
    { items: [], next_after: null },
    { items: [first], next_after: 0 },
    { items: [first], next_after: 1 },
    { items: [first, first], next_after: null },
  ]) {
    await assert.rejects(
      receiveCodes(async () => page, selection, signal),
      /异常|已变化/,
    );
  }
  for (const ids of [["a", "b"], ["b"]]) {
    await assert.rejects(
      receiveCodes(async () => ({ items: [first], next_after: null }), { kind: "renewal", ids }, signal),
      /已变化/,
    );
  }
  await assert.rejects(receiveCodes(assert.fail, selection, AbortSignal.abort()), { name: "AbortError" });
});
