import test from "node:test";
import assert from "node:assert/strict";
import {
  clearSearchHistory,
  historyScope,
  readQueries,
  rememberQuery,
  writeQueries,
} from "../src/lib/searchHistory.ts";

const user = { user_id: "reader", device: { device_id: "phone" } };
const here = historyScope(user, "all");

test("搜索记录限八条，按账号、设备、书库隔离，退出时只清除此会话", () => {
  const store = new Map();
  globalThis.sessionStorage = {
    key: (i) => [...store.keys()][i] || null,
    get length() {
      return store.size;
    },
    getItem: (key) => store.get(key),
    setItem: (key, value) => store.set(key, value),
    removeItem: (key) => store.delete(key),
  };
  try {
    const next = historyScope(user, "other");
    const tablet = historyScope({ ...user, device: { device_id: "phone-2" } }, "all");
    const guest = historyScope({ ...user, user_id: "visitor" }, "all");
    for (let n = 0; n < 11; n++) rememberQuery(here, "  测试 " + n);
    rememberQuery(here, "测试 8");
    rememberQuery(here, "   ");
    rememberQuery(here, "书".repeat(129));
    assert.deepEqual(
      readQueries(here),
      [8, 10, 9, 7, 6, 5, 4, 3].map((n) => "测试 " + n),
    );
    for (const key of [next, tablet, guest]) assert.deepEqual(readQueries(key), []);
    store.set(here, "{");
    assert.deepEqual(readQueries(here), []);
    store.set(here, JSON.stringify([1, null, {}, [], "鲁迅", "鲁迅 ", " ", "词".repeat(129)]));
    assert.deepEqual(readQueries(here), ["鲁迅"]);
    rememberQuery(next, "长篇");
    rememberQuery(tablet, "余华");
    rememberQuery(guest, "诗集");
    writeQueries(here, []);
    assert.deepEqual(readQueries(here), []);
    assert.deepEqual(readQueries(next), ["长篇"]);
    rememberQuery(here, "短篇");
    clearSearchHistory(user);
    assert.deepEqual(readQueries(next), []);
    assert.deepEqual(readQueries(here), []);
    assert.deepEqual(readQueries(tablet), ["余华"]);
    assert.deepEqual(readQueries(guest), ["诗集"]);
  } finally {
    delete globalThis.sessionStorage;
  }
});

test("储存被浏览器禁用时仍可搜索和清空", () => {
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    get() {
      throw new DOMException("Denied", "SecurityError");
    },
  });
  try {
    assert.deepEqual(rememberQuery(here, "文章", ["鲁迅"]), ["文章", "鲁迅"]);
    assert.deepEqual(readQueries(here), []);
    assert.doesNotThrow(() => clearSearchHistory(user));
    assert.doesNotThrow(() => writeQueries(here, []));
  } finally {
    delete globalThis.sessionStorage;
  }
});
