import assert from "node:assert/strict";
import test from "node:test";
import { messageDraft, audienceName, messageActionPath } from "../src/lib/messages.ts";

const chosen = new Map([["2", "听友会"], ["1", "试读组"]]);

test("target selection cannot accidentally widen to the entire site", () => {
  for (const audience of ["groups", "users"]) {
    assert.equal(messageDraft("标题", "内容", audience, new Map(), 5), undefined);
    assert.equal(messageDraft("标题", "内容", audience, chosen, 1), undefined);
    assert.deepEqual(messageDraft(" 标题 ", " 正文\n内容 ", audience, chosen, 2), {
      title: "标题", body: "正文\n内容", audience, target_ids: ["1", "2"],
    });
  }
  assert.deepEqual(messageDraft("标题", "内容", "all", chosen, 1).target_ids, []);
  assert.equal(audienceName("all", []), "全站用户");
  assert.equal(audienceName("groups", [...chosen.values()]), "角色组 · 听友会、试读组");
});

test("empty or oversized titles and bodies cannot be previewed", () => {
  for (const [title, body] of [[" ", "body"], ["title", "\n"], ["书".repeat(101), "x"], ["x", "书".repeat(4001)]]) {
    assert.equal(messageDraft(title, body, "all", new Map(), 10), undefined);
  }
  assert.ok(messageDraft("书".repeat(100), "文".repeat(4000), "all", new Map(), 10));
});

test("recall and history removal are distinct and only active deletion opts into recall", () => {
  const sent = { message_id: "m", recalled_at: null };
  const recalled = { ...sent, recalled_at: "2026-12-24T01:00:00Z" };
  assert.equal(messageActionPath(sent, "recall"), "/admin/messages/m");
  assert.equal(messageActionPath(recalled, "remove"), "/admin/messages/m/history");
  assert.equal(messageActionPath(sent, "remove"), "/admin/messages/m/history?recall=true");
});

test("signup delivery is opt-in and cannot follow a switch to groups or individual users", () => {
  const draft = (audience, enabled) => messageDraft("标题", "正文", audience, chosen, 5, enabled);
  assert.deepEqual(draft("all"), { title: "标题", body: "正文", audience: "all", target_ids: [] });
  assert.deepEqual(draft("all", true), { ...draft("all"), include_future_users: true });
  assert.deepEqual(draft("all", false), draft("all"));
  for (const audience of ["users", "groups"]) {
    assert.deepEqual(draft(audience, true), draft(audience));
    assert.equal(draft(audience, true).include_future_users, undefined);
  }
});
