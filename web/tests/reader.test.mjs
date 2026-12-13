import test from "node:test";
import assert from "node:assert/strict";
import { anySignal, timeoutSignal, checkAbort } from "../src/lib/abort.ts";
import { ApiError, describeError } from "../src/lib/api.ts";
import { chapterTitle, playbackBlock, progressPercent, sections } from "../src/lib/books.ts";
import { availableSorts, catalogQuery, linkToEntity } from "../src/lib/catalog.ts";
import { appendBook, appendBooks, nextPlayable, saveCollection } from "../src/lib/collections.ts";
import { attachments } from "../src/lib/downloads.ts";
import { downloadRecords, forgetDownload, rememberDownload } from "../src/lib/downloadRecords.ts";
import {
  formatClock,
  INVITE_CODE_RE,
  inviteDisplay,
  normalizeInvite,
  QUEUE_COLLECTION_ID,
} from "../src/lib/format.ts";
import { bookLink, chapterIndexAt, chapterTargetAt, positionAt, sharedPosition } from "../src/lib/position.ts";
import { seekAudio } from "../src/lib/mediaSeek.ts";

const item = "00000000-0000-4000-8000-000000000001";
const version = "00000000-0000-4000-8000-000000000002";
const track = "00000000-0000-4000-8000-000000000003";
const site = { web_playback: true, maintenance: false };
const timeline = {
  media_version_id: version,
  duration_ms: 92056,
  chapters: [],
  tracks: [
    { track_id: "A", label: "上", ordinal: 1, offset_ms: 0, duration_ms: 46028 },
    { track_id: "B", label: null, ordinal: 2, offset_ms: 46028, duration_ms: 46028 },
  ],
};

test("目录只传有效筛选字段，保留书库范围与不透明游标", () => {
  const filter = new URL(linkToEntity("author_id", item, "李 & 朱"), "https://example.invalid").searchParams;
  filter.set("availability", "constructor");
  filter.set("sort", "volume");
  filter.set("series_id", "invalid");
  filter.set("library_id", item);
  filter.set("q", "  听+书  ");
  filter.set("page", "1/+2=");
  const { params, filters, sort } = catalogQuery(filter, new URLSearchParams({ library_id: version }));
  assert.deepEqual(Object.fromEntries(params), {
    library_id: version,
    author_id: item,
    q: "听+书",
    cursor: "1/+2=",
    sort: "relevance",
    limit: "36",
    cards: "true",
  });
  assert.equal(sort, "relevance");
  assert.deepEqual(filters, [{ field: "author_id", label: "作者 · 李 & 朱" }]);
  assert.equal(
    Array.from(catalogQuery(new URLSearchParams({ q: "🌱".repeat(130) }), new URLSearchParams()).q).length,
    128,
  );
});

test("书目卡片和收听状态、录音筛选只接受约定值", () => {
  const params = (q) => catalogQuery(new URLSearchParams(q), new URLSearchParams());
  const selection = params("listening=not_started&has_audio=false&cards=false");
  assert.equal(selection.params.get("cards"), "true");
  assert.equal(selection.params.get("has_audio"), "false");
  assert.equal(selection.params.get("listening"), "not_started");
  assert.deepEqual(
    selection.filters.map((f) => f.label),
    ["暂无录音", "未听"],
  );
  for (const key of ["constructor", "all", "none", "falsey"]) {
    assert.equal(params({ listening: key, has_audio: key }).filters.length, 0);
  }
});

test("卷序需要系列，拼写容错只用于 6 到 32 个拉丁字母", () => {
  assert.deepEqual(availableSorts("", false), ["title"]);
  assert.deepEqual(availableSorts("", true), ["volume", "title"]);
  for (const s of ["abcde", "ABC123", "a".repeat(33), "旅行者的故事"])
    assert(!availableSorts(s, false).includes("approximate"));
  for (const s of ["Aurora", "A".repeat(32)]) assert(availableSorts(s, false).includes("approximate"));
});

test("只有当前可收听版本提供播放入口，空录音和空音轨均可浏览", () => {
  const book = {
    media_version_id: version,
    availability: "available",
    timeline,
    permissions: { play: true },
  };
  assert.equal(playbackBlock(book, site), "");
  assert.match(playbackBlock(book, { ...site, maintenance: true }), /维护/);
  assert.match(playbackBlock(book, { ...site, web_playback: false }), /网页播放/);
  assert.match(playbackBlock({ ...book, timeline: null, media_version_id: null }, site), /暂无录音/);
  assert.match(playbackBlock({ ...book, timeline: { ...timeline, tracks: null } }, site), /暂无录音/);
  assert.match(playbackBlock({ ...book, timeline: null, permissions: { play: false } }, site), /暂无录音/);
  assert.match(playbackBlock({ ...book, permissions: { play: false } }, site), /权限/);
  assert.match(
    playbackBlock({ ...book, availability: "unavailable", status_reason: "root_offline" }, site),
    /离线/,
  );
  assert.match(playbackBlock({ ...book, availability: "processing" }, site), /处理/);
  assert(playbackBlock(book, null));
});

test("分享只携带书目、录音版本和准确位置，拒绝越界、重复和过期位置", () => {
  const page = new URL("https://example.invalid/app/?q=private#invite=private");
  assert.equal(bookLink(page, item), "https://example.invalid/app/#/reader/book/" + item);
  const link = bookLink(page, item, positionAt(timeline, 46_028));
  assert.equal(link, bookLink(page, item) + "?at_ms=46028&version=" + version);
  const params = new URLSearchParams(link.split("?")[1]);
  assert.equal(sharedPosition(params, timeline), 46028);
  assert.equal(sharedPosition(params, null), "stale");
  assert.equal(sharedPosition(params, { ...timeline, media_version_id: item }), "stale");
  assert.equal(sharedPosition(new URLSearchParams(), timeline), null);
  for (const ms of ["-1", "1.2", "NaN", "0x20", "1e3", "92056", "", "9999999999999999"]) {
    params.set("at_ms", ms);
    assert.equal(sharedPosition(params, timeline), "invalid");
  }
  params.set("at_ms", "0");
  assert.equal(sharedPosition(params, timeline), 0);
  params.append("at_ms", "1");
  assert.equal(sharedPosition(params, timeline), "invalid");
});

test("媒体元素将起点截到缓冲区末尾时，等待可定位后重试", async () => {
  class Buffered extends EventTarget {
    HAVE_METADATA = 1;
    readyState = 1;
    duration = 330;
    limit = 4.08;
    seekable = { length: 1, start: () => 0, end: () => this.limit };
    seconds = 0;
    attempts = [];
    set currentTime(value) {
      this.seconds = Math.min(value, this.limit);
      this.attempts.push(this.seconds);
      this.seeking = true;
      queueMicrotask(() => {
        this.seeking = false;
        this.dispatchEvent(new Event("seeked"));
      });
    }
    get currentTime() {
      return this.seconds;
    }
  }
  const audio = new Buffered();
  const locating = seekAudio(audio, 245, new AbortController().signal);
  setTimeout(() => {
    audio.limit = 330;
    audio.dispatchEvent(new Event("progress"));
  }, 20);
  await locating;
  assert.deepEqual(audio.attempts, [4.08, 245]);
  assert.equal(audio.currentTime, 245);
});

test("切换书目时，旧请求不可继续跳转或播放", async () => {
  const audio = Object.assign(new EventTarget(), { HAVE_METADATA: 1, readyState: 0, currentTime: 0 });
  const controller = new AbortController();
  const pending = seekAudio(audio, 12, controller.signal);
  controller.abort();
  audio.dispatchEvent(new Event("loadedmetadata"));
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(audio.currentTime, 0);
});

test("毫秒时间轴在精确边界进入下一轨，末尾仍属于最后一轨", () => {
  assert.equal(positionAt(timeline, -10).book_ms, 0);
  assert.equal(positionAt(timeline, 46027).track_id, "A");
  assert.deepEqual(positionAt(timeline, 46028), {
    media_version_id: version,
    track_id: "B",
    book_ms: 46028,
    track_ms: 0,
  });
  assert.equal(positionAt(timeline, 99999).track_ms, 46028);
  assert.equal(positionAt(timeline, 61500.6).book_ms, 61501);
  assert.throws(() => positionAt(timeline, NaN));
  assert.throws(() => positionAt({ ...timeline, tracks: null }, 1000));
  assert.equal(formatClock(100 * 3600000 + 61000), "100:01:01");
  assert.equal(progressPercent(99, 0), 0);
  assert.equal(progressPercent(109, 100), 100);
  assert.equal(progressPercent(-4, 100), 0);
});

test("长目录按时间定位，保留重叠章节的原始优先级、间隙和切章容差", () => {
  const chapters = Array.from({ length: 1_000 }, (_, i) => ({
    start_ms: i * 5_000,
    end_ms: i * 5_000 + (i % 7 === 0 ? 13_000 : 3_000),
  }));
  const times = [-1, 0, 4_900, 5_000, 8_000, 13_000, 14_999, 15_000, 16_200, 16_201, 5_000_000];
  for (let i = 0; i < chapters.length; i++) times.push(i * 5_000 + (i * 97) % 5_000);
  for (const ms of times) {
    const active = chapters.findIndex((ch) => ch.start_ms <= ms && ms < ch.end_ms);
    const next = chapters.find((ch) => ch.start_ms > ms + 100)?.start_ms;
    const previous = chapters.findLast((ch) => ch.start_ms < ms - 1200)?.start_ms ?? 0;
    assert.equal(chapterIndexAt(chapters, ms), active);
    assert.equal(chapterTargetAt(chapters, ms, 1), next);
    assert.equal(chapterTargetAt(chapters, ms, -1), previous);
  }
  assert.equal(chapterIndexAt([], 0), -1);
  assert.equal(chapterIndexAt([{ start_ms: 10, end_ms: 20 }], 9), -1);
});

test("无内嵌章节时使用音轨，新章节可以跨轨", () => {
  const fallback = sections(timeline);
  assert.deepEqual(fallback[1], { chapter_id: "B", title: "音轨 2", start_ms: 46028, end_ms: 92056 });
  const chapters = [{ title: "第一章", start_ms: 0, end_ms: 67000 }];
  assert.equal(sections({ ...timeline, chapters }), chapters);
  assert.deepEqual(sections({ ...timeline, tracks: null }), []);
});

test("书单保存携带可见旧成员与修订，追加冲突后仅重试一次", async () => {
  const original = { collection_id: QUEUE_COLLECTION_ID, name: null, revision: 1, items: [{ item_id: "a" }] };
  const writes = [];
  const request = async (path, method, body, key) => {
    if (method !== "PUT")
      return {
        items: [
          writes.length
            ? { ...original, revision: 2, items: [...original.items, { item_id: "b" }] }
            : original,
        ],
      };
    writes.push({ path, body, key });
    if (writes.length === 1) throw new ApiError(409, "REVISION_MISMATCH", "冲突", 0);
  };
  assert.equal(await appendBook(request, QUEUE_COLLECTION_ID, item), true);
  assert.equal(writes.length, 2);
  assert.deepEqual(writes[1].body, {
    name: null,
    expected_revision: 2,
    base_item_ids: ["a", "b"],
    item_ids: ["a", "b", item],
  });
  assert.notEqual(writes[0].key, writes[1].key);
  assert.equal(await appendBook(request, QUEUE_COLLECTION_ID, "b"), false);
  assert.equal(writes.length, 2);
  let attempts = 0;
  await assert.rejects(
    appendBook(
      async (_, method) => {
        if (method !== "PUT") return { items: [original] };
        attempts++;
        throw new ApiError(409, "REVISION_MISMATCH", "冲突", 0);
      },
      QUEUE_COLLECTION_ID,
      item,
    ),
    /冲突/,
  );
  assert.equal(attempts, 2);
  await assert.rejects(
    appendBook(async () => ({ items: [] }), item, track),
    /已删除/,
  );
  await assert.rejects(
    appendBook(
      async () => ({ items: [{ ...original, items: Array(100).fill({ item_id: "a" }) }] }),
      QUEUE_COLLECTION_ID,
      item,
    ),
    /100/,
  );
  await saveCollection(request, original, [], "重命名");
  assert.deepEqual(writes.at(-1).body.item_ids, []);
});

test("下载地址只能来自对应书目和版本的同源附件目录", () => {
  const url = "/api/v1/media/" + version + "/downloads/" + track;
  const manifest = { item_id: item, media_version_id: version, files: [{ url }] };
  assert.deepEqual(
    attachments(manifest, item, version).map((file) => file.url),
    [url],
  );
  for (const invalid of [
    null,
    { ...manifest, item_id: track },
    { ...manifest, media_version_id: track },
    ...[
      url + "?token=x",
      url.replace(version, item),
      "https://example.invalid" + url,
      url + "/other",
      null,
    ].map((value) => ({ ...manifest, files: [{ url: value }] })),
  ]) {
    assert.throws(() => attachments(invalid, item, version), ApiError);
  }
});

test("下载记录按账号与设备隔离，去重并忽略损坏的本地记录", () => {
  const store = new Map();
  globalThis.sessionStorage = {
    getItem: (k) => store.get(k),
    setItem: (k, v) => store.set(k, v),
    removeItem: (k) => store.delete(k),
  };
  try {
    const reader = { user_id: item, device: { device_id: track } };
    const row = { item_id: item, version, title: "测试书目", index: 0, time: Date.now() };
    for (let i = 0; i < 38; i++) rememberDownload(reader, { ...row, index: i });
    rememberDownload(reader, { ...row, index: 14 });
    const rows = downloadRecords(reader);
    assert.equal(rows.length, 30);
    assert.equal(rows[0].index, 14);
    assert.equal(rows.filter((r) => r.index === 14).length, 1);
    assert.equal(downloadRecords({ ...reader, user_id: version }).length, 0);
    assert.equal(downloadRecords({ ...reader, device: { device_id: item } }).length, 0);
    assert.equal(forgetDownload(reader, { ...row, index: 14, time: row.time - 1 }).length, 30);
    assert.equal(forgetDownload(reader, { ...row, index: 14 }).length, 29);
    assert.ok(downloadRecords(reader).every((record) => record.index !== 14));
    const key = [...store.keys()][0];
    store.set(key, "[");
    assert.deepEqual(downloadRecords(reader), []);
    store.set(key, JSON.stringify([row, { ...row, index: -2 }, { ...row, time: 1e17 }, null]));
    assert.deepEqual(downloadRecords(reader), [row]);
    rememberDownload(reader);
    assert.equal(store.size, 0);
  } finally {
    delete globalThis.sessionStorage;
  }
});

test("旧浏览器合并取消信号后保留首个原因，超时可识别", async () => {
  const saved = [AbortSignal.any, AbortSignal.timeout];
  try {
    AbortSignal.any = undefined;
    AbortSignal.timeout = undefined;
    const a = new AbortController(),
      b = new AbortController();
    const combined = anySignal([a.signal, b.signal]);
    b.abort(new Error("second first"));
    a.abort();
    assert.throws(() => checkAbort(combined), /second first/);
    assert.equal(anySignal([b.signal]).reason, b.signal.reason);
    const timeout = timeoutSignal(1);
    await new Promise((resolve) => timeout.addEventListener("abort", resolve, { once: true }));
    assert.match(describeError(timeout.reason), /超时/);
  } finally {
    [AbortSignal.any, AbortSignal.timeout] = saved;
  }
});

test("邀请码兼容短码和旧链接，维护提示保留服务端语义", () => {
  const legacy = "A-_" + "x".repeat(40);
  const site = "https://library.invalid";
  assert(INVITE_CODE_RE.test(legacy));
  assert.equal(normalizeInvite(site + "/app/#invite=" + legacy, site), legacy);
  assert.equal(normalizeInvite(" 2bcd5-fGHjk ", site), "2BCD5FGHJK");
  assert.equal(inviteDisplay("2BCD5FGHJK"), "2BCD5-FGHJK");
  assert.equal(normalizeInvite(site + "/app/#invite=2bcd5%20FGHJK", site), "2BCD5FGHJK");
  for (const raw of [
    "1111111111",
    "IO34567890",
    "https://foreign.invalid/app/#invite=2BCD5FGHJK",
    site + "/app/#invite=",
    site + "/app/#invite=%",
  ]) {
    const value = normalizeInvite(raw, site);
    assert(value && !INVITE_CODE_RE.test(value));
  }
  for (const code of ["x".repeat(42), "x".repeat(44), "x".repeat(42) + "="])
    assert(!INVITE_CODE_RE.test(code));
  assert.equal(describeError(new ApiError(503, "SITE_MAINTENANCE", "暂停播放", 0)), "暂停播放");
  assert.match(describeError(new ApiError(429, "RATE_LIMITED", "", 10)), /10 秒/);
  assert.match(describeError(new ApiError(429, "LIMIT", "", 0, "devices")), /设备/);
  for (const reason of ["scan_queue", "transcode_queue"]) {
    const personal = new ApiError(429, "QUOTA_EXCEEDED", "", 2, reason, 3);
    const site = new ApiError(503, "TEMPORARY_UNAVAILABLE", "", 2, reason, 120);
    assert.match(describeError(personal), /此账号.*3 项/);
    assert.match(describeError(site), /全站.*队列已满/);
  }
});

test("批量选书保留点击顺序，去掉已有和重复项，冲突后与另一台设备的新增项合并", async () => {
  let round = 0;
  const list = (strings) => ({
    collection_id: "list",
    name: "周末",
    revision: round + 1,
    items: strings.map((item_id) => ({ item_id })),
  });
  let written = [];
  const request = async (path, method, body) => {
    if (!method) return { items: [list(round ? ["X", "D"] : ["X"])] };
    assert.equal(method, "PUT");
    written.push(body.item_ids);
    if (!round++) throw new ApiError(409, "REVISION_MISMATCH", "修订不匹配");
    return { revision: 3 };
  };
  assert.equal(await appendBooks(request, "list", ["A", "X", "D", "B", "A"]), 2);
  assert.deepEqual(written, [
    ["X", "A", "D", "B"],
    ["X", "D", "A", "B"],
  ]);
  assert.equal(await appendBooks(request, "list", ["D"]), 0);
  assert.equal(written.length, 2);
  await assert.rejects(
    appendBooks(
      request,
      "list",
      Array.from({ length: 99 }, (_, i) => String(i)),
    ),
    /最多/,
  );
});
test("队列跳过无录音或无权播放的书，列表删除正在播放的书后不擅自续播", () => {
  const items = [false, true, false, true].map((playable, i) => ({
    item_id: "book" + i,
    preview: { playable },
  }));
  assert.equal(nextPlayable(items).item_id, "book1");
  assert.equal(nextPlayable(items, "book1").item_id, "book3");
  assert.equal(nextPlayable(items, "book3"), undefined);
  assert.equal(nextPlayable(items, "deleted"), undefined);
  assert.equal(nextPlayable([{ item_id: "legacy" }]).item_id, "legacy");
});

test("章节列表只省略与当前序号一致的补零编号", () => {
  assert.equal(chapterTitle("0001 科学边界", 1), "科学边界");
  assert.equal(chapterTitle("0012_回到故乡", 12), "回到故乡");
  assert.equal(chapterTitle("0098-灯塔", 2), "0098-灯塔");
  assert.equal(chapterTitle("0002", 2), "0002");
  assert.equal(chapterTitle("1984 第一部", 1984), "1984 第一部");
  assert.equal(chapterTitle("第 1 章 风起", 1), "第 1 章 风起");
});
