import assert from "node:assert/strict";
import test from "node:test";
import { loadModuleOnce } from "../src/lib/assets.ts";
import { withBookFavorite, withFavorite } from "../src/lib/books.ts";
import { forgetDevice, rememberDevice, savedDevice } from "../src/lib/device.ts";
import { readLibraries } from "../src/lib/libraries.ts";
import { authorized, identityKey, identityScope, isUnauthorized } from "../src/lib/api.ts";

test("路由预载与首次渲染共用包含样式加载在内的完整 Promise", async () => {
  const styles = Promise.withResolvers();
  let calls = 0;
  const load = loadModuleOnce(async () => {
    calls++;
    await styles.promise;
    return "ready";
  });
  assert.equal(calls, 0);
  const early = load();
  assert.equal(load(), early);
  styles.resolve();
  assert.equal(await load(), "ready");
  assert.equal(calls, 1);
});

test("续签等待期间身份变化，旧写入不能在新会话下重试", async (t) => {
  const identity = { user_id: "reader", device: { device_id: "phone" } };
  const previous = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  let active = identityScope(identity);
  const window = new EventTarget();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: (key) => (key === identityKey ? active : null) },
  });
  globalThis.window = window;
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, "localStorage", previous);
    else delete globalThis.localStorage;
    delete globalThis.window;
  });
  const refreshing = Promise.withResolvers();
  const resume = Promise.withResolvers();
  const calls = [];
  t.mock.method(globalThis, "fetch", async (url, options) => {
    calls.push(url);
    assert.equal(options.cache, "no-store");
    if (url === "/api/v1/auth/refresh") {
      refreshing.resolve();
      await resume.promise;
      return Response.json(identity);
    }
    return Response.json({ code: "UNAUTHENTICATED" }, { status: 401 });
  });
  const request = authorized(identity, "/me/shelf/book", "PUT");
  await refreshing.promise;
  active = "another:tablet";
  resume.resolve();
  await assert.rejects(request, isUnauthorized);
  assert.deepEqual(calls, ["/api/v1/me/shelf/book", "/api/v1/auth/refresh"]);
});

test("收藏只修改命中的卡片，保留游标、进度及其他书目引用", () => {
  const first = { item_id: "one", card: { favorite: false, progress_ms: 12 } };
  const second = { item_id: "two" };
  const page = { items: [first, second], cursor: "current", next_cursor: "more" };
  assert.equal(withFavorite(page, "missing", true), page);
  assert.equal(withFavorite(page, "two", true), page);
  const next = withFavorite(page, "one", true);
  assert.equal(next.cursor, "current");
  assert.equal(next.next_cursor, "more");
  assert.equal(next.items[1], second);
  assert.equal(first.card.favorite, false);
  assert.deepEqual(next.items[0].card, { favorite: true, progress_ms: 12 });
  assert.equal(withFavorite(next, "one", true), next);
  assert.deepEqual(withBookFavorite({ ...first, favorite: false }, true), {
    ...next.items[0],
    favorite: true,
  });
  assert.deepEqual(withBookFavorite({ ...second, favorite: false }, true), { ...second, favorite: true });
});

test("书库分页按编号去重，拒绝无进展、循环游标和错误格式", async () => {
  const paths = [];
  const bookcase = (name, library_id = "one") => ({ name, library_id });
  const result = await readLibraries(async (path) => {
    paths.push(path);
    return paths.length === 1
      ? { items: [bookcase("旧名称")], next_cursor: "a+b/=" }
      : { items: [bookcase("新名称"), bookcase("第二座", "two")], next_cursor: null };
  }, "/libraries");
  assert.deepEqual(paths, ["/libraries?limit=100", "/libraries?limit=100&cursor=a%2Bb%2F%3D"]);
  assert.deepEqual(result, [bookcase("新名称"), bookcase("第二座", "two")]);
  let page = 0;
  await assert.rejects(
    readLibraries(async () => {
      page++;
      assert(page <= 3);
      return { items: [bookcase("书库", String(page))], next_cursor: page % 2 ? "A" : "B" };
    }, "/libraries"),
    /分页未更新/,
  );
  assert.equal(page, 3);
  await assert.rejects(
    readLibraries(async () => ({ items: [], next_cursor: "A" }), "/libraries"),
    /未更新/,
  );
  await assert.rejects(
    readLibraries(async () => ({ items: {} }), "/libraries"),
    /格式异常/,
  );
});

test("设备撤销清除大小写别名，保留其他设备和进度草稿，写满时不干扰登录", () => {
  const values = new Map([["audnext:playback:draft", "phone"]]);
  const storage = {
    get length() {
      return values.size;
    },
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
    removeItem: (key) => values.delete(key),
    key: (i) => [...values.keys()][i] ?? null,
  };
  rememberDevice("Reader", "phone", storage);
  assert.equal(savedDevice("reader", storage), "phone");
  rememberDevice("READER", "phone", storage);
  rememberDevice("Other", "tablet", storage);
  forgetDevice("phone", storage);
  assert.equal(savedDevice("Reader", storage), null);
  assert.equal(savedDevice("READER", storage), null);
  assert.equal(savedDevice("reader", storage), null);
  assert.equal(savedDevice("other", storage), "tablet");
  assert.equal(values.get("audnext:playback:draft"), "phone");
  storage.setItem = () => {
    throw new DOMException("Full", "QuotaExceededError");
  };
  assert.doesNotThrow(() => rememberDevice("Reader", "new", storage));
});
