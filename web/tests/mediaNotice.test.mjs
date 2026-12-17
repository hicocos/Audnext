import assert from "node:assert/strict";
import test from "node:test";
import { auditTitle } from "../src/lib/audit.ts";
import {
  bookTemplate,
  guideDraft,
  guideIssues,
  guideLinks,
  guideSettings,
  parseGuideFile,
  preferredLink,
  sameGuide,
  serializeGuide,
  sampleItemId,
} from "../src/lib/mediaNotice.ts";

const old = {
  message: "请在客户端继续收听",
  open_url: "https://example.org/{item_id}",
  download_url: "https://example.org/d",
};
const full = {
  ...old,
  open_label: "打开听书",
  download_label: "获取应用",
  description: "请先登录",
  ios_url: "https://example.org/ios",
  android_url: "https://example.org/android",
  qr_mode: "book",
  home_action: "app",
};

test("从普通 App 地址生成可撤销的书目模板，多个 UUID 时不猜测", () => {
  const host = "https://app.example.org";
  for (const [before, after] of [
    ["", "/{item_id}"],
    ["/read/", "/read/{item_id}"],
    ["/read?book=", "/read?book={item_id}"],
    ["/read?from=web", "/read?from=web&item_id={item_id}"],
    ["/#/read", "/#/read/{item_id}"],
    ["/read/" + sampleItemId + "?source=web", "/read/{item_id}?source=web"],
    ["/read/%7Bitem_id%7D", "/read/{item_id}"],
  ])
    assert.equal(bookTemplate(host + before)?.url, host + after);
  for (const url of [
    "http://app.test",
    host + "/{item_id}",
    host + "/?token=t",
    host + "/" + sampleItemId + "/" + sampleItemId,
  ])
    assert.equal(bookTemplate(url), undefined);
});

test("审计能区分下载调整和明确确认的播放风险", () => {
  assert.equal(
    auditTitle({
      action: "plugin_package_enabled",
      details: { plugin_id: "notice", confirmed_access_risk: true },
    }),
    "启用插件 · notice · 已确认播放风险",
  );
  assert.equal(
    auditTitle({ action: "plugin_package_downloads_changed", details: { downloads_disabled: true } }),
    "设置暂停音频下载",
  );
});

test("旧设置无损保存，公开引导文件只携带可见内容", () => {
  assert.deepEqual(guideSettings(guideDraft(old)), old);
  assert(sameGuide(guideDraft(old), guideDraft({ ...old, message: "  " + old.message + " " })));
  const saved = serializeGuide({ ...full, downloads_disabled: true, secret: "private" }, "site-policy");
  assert(!saved.includes("secret") && !saved.includes("downloads_disabled"));
  assert.deepEqual(parseGuideFile(saved, "site-policy"), full);
  assert.throws(() => parseGuideFile(saved, "different"));
  for (const bad of [
    { open_url: 1 },
    { downloads_disabled: false },
    { qr_mode: "bad" },
    { android_url: "http://app.example" },
  ]) {
    assert.throws(() =>
      parseGuideFile(JSON.stringify({ ...JSON.parse(saved), settings: { ...full, ...bad } }), "site-policy"),
    );
  }
  assert.throws(() => parseGuideFile("null", "site-policy"));
  assert.throws(() => parseGuideFile("x".repeat(17000), "site-policy"));
});

test("链接只接受安全 HTTPS 和一个书目占位符，不会误公开临时密钥", () => {
  for (const open_url of [
    "javascript:alert(1)",
    "https://user:pass@test.me/a",
    "https://{item_id}.example.org/",
    "https://app.example.org/{item_id}/{item_id}",
    "https://example.org/?%73ig=secret",
    "https://example.org/?ACCESS_TOKEN=secret",
    "https://example.org/a b",
    "https://example.org\\path",
    "https://example.org/#id_token=secret",
    "https://example.org/#/books/{item_id}?%73ig=private",
    "https://example.org/" + "词".repeat(400),
  ]) {
    const item = { ...full, open_url };
    assert(guideIssues(item).open_url, open_url);
    assert.equal(guideLinks(item, sampleItemId).open, undefined);
  }
  assert(guideIssues({ ...full, description: "test\n换行" }).description);
  assert(guideIssues({ ...full, download_label: "x".repeat(13) }).download_label);
  assert(guideIssues({ ...full, message: "a\u202Eb" }).message);
  assert(guideIssues({ ...full, open_url: "" }).open_url);
  assert.equal(guideLinks(full, "a/?#").open.url, "https://example.org/a%2F%3F%23");
  assert.equal(
    guideIssues({ ...full, open_url: "https://example.org/#/book/{item_id}?from=reader" }).open_url,
    undefined,
  );
});

test("二维码首选本书，下载页仅提供下载地址，手机优先匹配平台", () => {
  assert.equal(preferredLink(guideLinks(full, sampleItemId).choices, "iPhone").key, "open_url");
  const { choices, open } = guideLinks(full);
  assert.equal(open, undefined);
  assert.equal(preferredLink(choices, "iPhone OS").key, "ios_url");
  assert.equal(preferredLink(choices, "Android").key, "android_url");
  assert.equal(preferredLink(choices, "Desktop").key, "download_url");
  assert.equal(guideLinks({ ...full, qr_mode: "none" }, sampleItemId).qr, false);
  assert.equal(guideLinks({ ...old, download_url: "" }, sampleItemId).choices.length, 0);
  assert.equal(preferredLink([], ""), undefined);
});
