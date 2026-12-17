import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import {
  checkLocalManifest,
  normalizeHash,
  parsePluginLink,
  privateLinkSummary,
  readPluginFile,
  verifyRaw,
} from "../src/lib/pluginLoader.ts";

test("隐藏临时链接参数，完整地址只用于读取，两个摘要必须一致", () => {
  const digest = "d5".repeat(32);
  const url = "https://files.example.org/p/secret.zip?t=private#sha256=" + digest;
  assert.equal(normalizeHash("  " + digest.toUpperCase()), digest);
  assert.equal(normalizeHash("sha256:" + digest), digest);
  assert.equal(normalizeHash(digest + "  下载的 文件.zip"), digest);
  assert.equal(normalizeHash(digest + " *file.zip"), digest);
  assert.throws(() => normalizeHash(digest + "  file.zip\n" + digest + "  other.zip"));
  assert.throws(() => normalizeHash(digest + "  file.zip" + digest + "  other.zip"));
  assert.equal(normalizeHash(" "), undefined);
  assert.throws(() => normalizeHash("aa"));
  assert.deepEqual(parsePluginLink("  " + url, digest), { url, host: "files.example.org" });
  assert.throws(() => parsePluginLink(url, "0".repeat(64)));
  assert.equal(privateLinkSummary(url), "https://files.example.org/…");
  assert.equal(privateLinkSummary("https://name:secret@example.org/"), "https://example.org/…");
  for (const bad of [
    "http://test.org/f",
    "https://test.org/file#sha256=xyz",
    "https://test.org:8080",
    "https://example.org/\u202eabc",
    "https:///example.org/",
    "https://example.org/" + "字".repeat(1400),
    "https://u:p@somewhere.test/",
    "https://x.invalid/hello world",
    "file:///tmp/x",
    "https://x.test/a\\b",
  ]) {
    assert.throws(() => parsePluginLink(bad));
  }
});

test("本地 JSON 保留原字节，损坏编码、空文件和超限包在上传前拒绝", async () => {
  const raw = '{"name":"测试"}\r\n';
  const hash = createHash("sha256").update(raw).digest("hex");
  assert.deepEqual(await readPluginFile(new File([raw], "package.json")), { package: raw });
  assert.deepEqual(await readPluginFile(new File([raw], "package.json"), hash), { package: raw });
  await assert.rejects(readPluginFile(new File([raw], "package.json"), "0".repeat(64)), /停止上传/);
  await verifyRaw(raw, hash);
  await assert.rejects(verifyRaw(raw + " ", hash));
  for (const bytes of [[], [255, 255], new Uint8Array(16385)]) {
    await assert.rejects(readPluginFile(new File([new Uint8Array(bytes)], "package.json")));
  }
});

test("允许 UTF-8 BOM，错选配置、无关文本和地址时先在本机提示", async () => {
  const raw = '\ufeff{"schema_version":1,"id":"test","permissions":["catalog.read"]}\r\n';
  checkLocalManifest(raw);
  assert.deepEqual(await readPluginFile(new File([raw], "test.abplugin.json")), { package: raw });
  for (const text of [
    "",
    "<html>",
    "null",
    "https://example.org/file",
    '{"settings":{}}',
    '{"format":"audnext.media-notice.v1"}',
  ]) {
    assert.throws(() => checkLocalManifest(text));
  }
  await assert.rejects(readPluginFile(new File([new Uint8Array([80, 75, 3, 4])], "notes.docx")));
});

test("ZIP 在浏览器端编码可逆，恰好达到上限仍可送检", async () => {
  const bytes = new Uint8Array(128 * 1024);
  bytes.set([80, 75, 3, 4]);
  bytes[bytes.length - 1] = 0xff;
  const { archive } = await readPluginFile(new File([bytes], "bundle.zip"));
  assert.deepEqual(Buffer.from(archive, "base64"), Buffer.from(bytes));
  await assert.rejects(readPluginFile(new File([bytes, "x"], "bundle.zip")));
});
