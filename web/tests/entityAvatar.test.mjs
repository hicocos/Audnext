import assert from "node:assert/strict";
import test from "node:test";
import { avatarLink, avatarSource } from "../src/lib/entityAvatar.ts";

test("头像只接受无身份凭据的 HTTPS 直链，保留查询参数", () => {
  const url = "https://img.example.org/a%20b.jpg?key=a&format=webp";
  assert.equal(avatarLink(" " + url + " "), url);
  assert.equal(
    avatarLink("HTTPS://img.example.org/头像.jpg"),
    "https://img.example.org/%E5%A4%B4%E5%83%8F.jpg",
  );
  for (const invalid of [
    "",
    "http://example.org/a",
    "//example.org/a",
    "https:///img",
    "https://user:pass@example.com",
    "blob:test",
    "data:image/png;base64,AQID",
    "javascript:test",
    "https://exam\nple.com",
    "https://example.com\\test",
  ]) {
    assert.equal(avatarLink(invalid), undefined);
  }
});

test("已上传的头像只引用站内图片编号", () => {
  const avatar_id = "00000000-0000-4000-8000-000000000001";
  assert.equal(avatarSource({ avatar_id, url: null }), "/api/v1/discovery/avatars/" + avatar_id);
  assert.equal(avatarSource({ avatar_id: "../me", url: null }), undefined);
  assert.equal(avatarSource({ avatar_id, url: "/api/v1/me" }), undefined);
});
