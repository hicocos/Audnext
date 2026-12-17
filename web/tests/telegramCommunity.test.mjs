import test from "node:test";
import assert from "node:assert/strict";
import {
  communityPayload,
  communityProblem,
  initialCommunity,
  requiredRooms,
  missingRooms,
} from "../src/lib/telegramCommunity.ts";

test("Community defaults never request freezing, notice or erasure", () => {
  const d = initialCommunity(9);
  assert.deepEqual(communityPayload(d), {
    revision: 9,
    prompt: d.prompt,
    channel: null,
    group: null,
    notify: false,
    delete_after_days: null,
  });
  assert.equal(communityProblem(d), "");
  assert.deepEqual(requiredRooms(), []);
  assert.equal(missingRooms(3), "频道和群组");
});

test("Public identifiers, private invite links and valid grace periods", () => {
  const d = initialCommunity(10);
  d.group.enabled = true;
  assert(communityProblem(d));
  d.group.target = "-1009990001234";
  d.group.url = "https://t.me/+abcdefghABCDEFG_1234";
  d.channel.enabled = true;
  for (const target of ["@news", "t.me/news", "https://t.me/news/", "-1004000456789"]) {
    d.channel.target = target;
    assert.equal(communityProblem(d), "");
  }
  for (const target of [
    "45678",
    "-0",
    "-4503599627370496",
    "https://t.me/+abcdefghABC",
    "https://t.me/admin/news",
    "https://t.me/bot?start=hi",
  ]) {
    d.channel.target = target;
    assert(communityProblem(d));
  }
  d.channel.target = "@news";
  for (const url of [
    "http://t.me/test",
    "https://t.me.invalid/news",
    "https://example.com/",
    "https://t.me/+invalid?bad",
  ]) {
    d.channel.url = url;
    assert(communityProblem(d));
  }
  d.channel.url = "";
  d.notify = true;
  d.deletion = true;
  for (const days of ["", "1.2", "0", "-1", "91", "1e1", "NaN"]) {
    d.days = days;
    assert(communityProblem(d));
  }
  for (const days of ["1", "7", "90"]) {
    d.days = days;
    assert.equal(communityProblem(d), "");
    assert.equal(communityPayload(d).delete_after_days, Number(days));
  }
  d.channel.enabled = false;
  d.group.enabled = false;
  assert.equal(communityPayload(d).delete_after_days, null);
  assert.equal(communityPayload(d).notify, false);
});
test("Saving any separate tab does not change numeric identities or activation state", () => {
  const saved = {
    channel: {
      enabled: true,
      chat_id: -1004000456789,
      title: "频道",
      url: "https://t.me/test",
      label: "订阅",
    },
    group: null,
    prompt: "请加入",
    notify: false,
    delete_after_days: 14,
  };
  const draft = initialCommunity(15, saved);
  assert.equal(draft.channel.target, String(saved.channel.chat_id));
  assert.deepEqual(requiredRooms(saved), ["channel"]);
  assert.equal(communityPayload(draft).delete_after_days, 14);
  assert(!("title" in communityPayload(draft).channel));
  assert(!("enabled" in communityPayload(draft)));
});
