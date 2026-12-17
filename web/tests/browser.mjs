import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname } from "node:path";
import { chromium, firefox, webkit } from "playwright-core";

const dist = new URL("../dist/", import.meta.url);
const read = (name) => readFile(new URL(name, dist));
const nginx = String(await readFile(new URL("../../deploy/render-nginx.py", import.meta.url)));
const appPolicy = nginx.match(/Content-Security-Policy "(default-src 'self'.+?frame-ancestors 'none')"/)?.[1];
assert(appPolicy);
const framePolicy = nginx.match(
  /Content-Security-Policy "(default-src 'none'.+?sandbox allow-scripts)"/,
)?.[1];
assert(framePolicy);
const inventory = new Set(JSON.parse(await read("web-build.json")));
const entry = String(await read("index.html"));
assert.equal(String(await read("app/index.html")), entry);
const release = entry.match(/<meta name="app-release" content="([\da-f]{32})"/)?.[1];
assert(release && !entry.includes("WEB_RELEASE"));
const assets = "/assets/" + release + "/";
const shell = JSON.parse(await read(assets.slice(1) + "shell.json"));
const example = Object.keys(shell).filter((path) => path.includes("/catalog-export.abplugin-"));
assert.equal(example.length, 1);
assert.deepEqual(
  await read(example[0].slice(1)),
  await readFile(new URL("../../docs/plugins/catalog-export.abplugin.json", import.meta.url)),
);
for (const [path, digest] of Object.entries(shell)) {
  assert(path.startsWith(assets) && inventory.has(path.slice(1)), path);
  assert.equal(
    createHash("sha256")
      .update(await read(path.slice(1)))
      .digest("hex"),
    digest,
    path,
  );
}
for (const [, path] of entry.matchAll(/(?:src|href)="([^"]+)"/g)) assert(Object.hasOwn(shell, path), path);
for (const [rel, file] of [
  ["icon", "favicon.ico"],
  ["apple-touch-icon", "apple-touch-icon.png"],
]) {
  assert(entry.includes(`rel="${rel}" href="${assets}${file}"`), file);
  assert(inventory.has(file), file);
  assert.deepEqual(await read(file), await read(assets.slice(1) + file), file);
}
for (const size of [32, 64]) {
  const file = `favicon-${size}x${size}.png`;
  assert(entry.includes(`rel="icon" href="${assets}${file}"`), file);
  const png = await read(assets.slice(1) + file);
  assert.equal(png.readUInt32BE(16), size);
  assert.equal(png.readUInt32BE(20), size);
}
assert(String(await read("sw.js")).includes(assets + "shell.json"));
console.log("✓ 入口与静态资源清单一致", release);

const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript",
  ".css": "text/css",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".webp": "image/webp",
  ".avif": "image/avif",
  ".json": "application/json",
};
export async function serveBuild(handleAPI) {
  const errors = [];
  const server = createServer(async (req, res) => {
    const path = new URL(req.url, "http://localhost").pathname;
    if (handleAPI && path.startsWith("/api/v1/")) {
      try {
        await handleAPI(path.slice("/api/v1".length), req, res);
      } catch (error) {
        errors.push(error instanceof Error ? error.message : String(error));
        if (!res.headersSent) res.writeHead(500);
        res.end();
      }
      return;
    }
    const name = path.slice(1) + (path.endsWith("/") ? "index.html" : "");
    if (!inventory.has(name)) {
      errors.push("未发布的资源 " + name);
      res.writeHead(404).end();
      return;
    }
    res
      .writeHead(200, {
        ...(name.endsWith(".woff2") ? { "Access-Control-Allow-Origin": "*" } : {}),
        "Cache-Control": name.startsWith("assets/") ? "public, max-age=31536000, immutable" : "no-cache",
        "Content-Type": types[extname(name)] || "application/octet-stream",
        "Content-Security-Policy": name.endsWith("/geetest-frame.html") ? framePolicy : appPolicy,
        "X-Content-Type-Options": "nosniff",
      })
      .end(await read(name));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const origin = "http://127.0.0.1:" + server.address().port;

  return { server, origin, errors };
}

// A viewport change can supersede an in-flight font load. Check the current
// font set after layout, within the page timeout, instead of holding a stale
// document.fonts.ready promise indefinitely.
export async function waitForLayout(page) {
  await page.waitForFunction(async () => {
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    return document.fonts.status === "loaded";
  });
}

export async function launchBrowser() {
  const engine = process.env.AUDNEXT_TEST_BROWSER || "chromium";
  assert(
    ["chromium", "firefox", "webkit"].includes(engine),
    "AUDNEXT_TEST_BROWSER must be chromium, firefox or webkit",
  );
  const executablePath =
    process.env.CHROMIUM || (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined);
  const browser = await { chromium, firefox, webkit }[engine].launch(
    engine === "chromium" ? { executablePath } : {},
  );
  console.log("✓", engine, browser.version());
  return browser;
}
