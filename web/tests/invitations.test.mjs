import test from "node:test";
import assert from "node:assert/strict";
import { INVITE_CODE_RE, inviteDisplay, normalizeInvite } from "../src/lib/format.ts";
import { copyableInvites, finishBatch, inviteLink, serviceDays } from "../src/lib/invitations.ts";
import { credentialsError } from "../src/lib/registration.ts";

const origin = "https://example.invalid";
const active = () => new AbortController().signal;

test("注册要求用户名、密码都达到 6 个 Unicode 字符，禁止汉字，长度按码点计", () => {
  assert.equal(credentialsError("Lioopp", "one123"), "");
  assert.equal(credentialsError("typed😁", "one12😁"), "");
  for (const [name, pass] of [
    ["", "one123"],
    ["Lioop", "one123"],
    ["Lioopp", "one12"],
    ["Lioopp", "one1😁"],
    ["汉字Lioopp", "one123"],
    ["Lioopp", "abcdef𠀀"],
    ["x".repeat(129), "one123"],
  ])
    assert.ok(credentialsError(name, pass));
});

test("新码可按 4 位分组输入，兼容旧码，链接只接受本站，服务时长按天", () => {
  const code = "ABCDEF234567";
  assert.equal(inviteDisplay(code), "ABCD-EF23-4567");
  assert.equal(normalizeInvite("abcd ef23-4567", origin), code);
  assert.equal(normalizeInvite(inviteLink(code, origin), origin), code);
  const legacy = "aB-".repeat(14) + "_";
  assert.equal(normalizeInvite(legacy, origin), legacy);
  assert.equal(normalizeInvite("abcde-23456", origin), "ABCDE23456");
  for (const link of [
    inviteLink(code, origin + ".other"),
    origin + "/x/#invite=" + code,
    origin + "/app/?q=1#invite=" + code,
    origin + "/app/#invite=%ZZ",
    origin + "/app/#invite=",
    "000000000000",
  ])
    assert(!INVITE_CODE_RE.test(normalizeInvite(link, origin)));
  assert.equal(serviceDays(1), "1 天");
  assert.equal(serviceDays(null), "长期");
});

test("邀请批次可从中途继续生成，取消后停止，拒绝无进展的响应", async () => {
  const progress = { batch_id: "one", generated: 400, quantity: 979 };
  const checkpoints = [];
  const issue = async (path, method, data) => {
    assert.equal(path, "/admin/invites/batches/one/generate");
    assert.equal(method, "POST");
    return { ...progress, generated: Math.min(progress.quantity, data.offset + 200) };
  };
  const done = await finishBatch(issue, progress, active(), (p) => checkpoints.push(p.generated));
  assert.deepEqual(checkpoints, [600, 800, 979]);
  assert.equal(done.generated, done.quantity);
  await assert.rejects(
    finishBatch(async () => progress, progress, active(), assert.fail),
    /进度/,
  );
  const controller = new AbortController();
  await assert.rejects(
    finishBatch(issue, progress, controller.signal, () => controller.abort()),
    { name: "AbortError" },
  );
});

test("复制跨页重查可用码，跳过已使用和已撤销的位置，不复制占位字符", async () => {
  const rows = Array.from({ length: 604 }, (_, index) => ({
    position: index + 1,
    code: String(index + 1),
    status: "active",
  })).filter((item) => ![1, 200, 202, 578].includes(item.position));
  const offsets = [];
  async function get(path, method) {
    const url = new URL(path, origin);
    assert.equal(url.pathname, "/admin/invites/batches/one/codes");
    assert.equal(method, "POST");
    assert.equal(url.searchParams.get("status"), "active");
    const after = Number(url.searchParams.get("after"));
    offsets.push(after);
    const rest = rows.filter((entry) => entry.position > after);
    const items = rest.slice(0, 200);
    return { items, next_after: items.length < rest.length ? items.at(-1).position : null };
  }
  assert.deepEqual(
    await copyableInvites(get, "one", new Set(), active()),
    rows.map((r) => r.code),
  );
  assert.deepEqual(offsets, [0, 203, 403]);
  offsets.length = 0;
  assert.deepEqual(await copyableInvites(get, "one", new Set([604, 3, 578]), active()), ["3", "604"]);
  assert.deepEqual(offsets, [2, 577]);
  await assert.rejects(copyableInvites(get, "one", new Set([200]), active()), /没有可复制/);
  rows[0].code = null;
  await assert.rejects(copyableInvites(get, "one", new Set(), active()), /无法重新读取/);
});

test("网页设备自动命名只保留设备类别和浏览器大版本", async () => {
  const { deviceLabel } = await import("../src/lib/device.ts");
  const cases = [
    [
      "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 Chrome/131.0 Mobile Safari/537.36",
      "Android 手机 · Chrome 131",
    ],
    ["Mozilla/5.0 (Linux; Android 14; Tablet) Chrome/121.3 Safari/537.36", "Android 平板 · Chrome 121"],
    [
      "Mozilla/5.0 (iPhone; CPU iPhone OS 18_2 like Mac OS X) Version/18.0 Mobile/15E148 Safari/604.1",
      "iPhone · Safari 18",
    ],
    [
      "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0) CriOS/132.0 Mobile/15E148 Safari/604.1",
      "iPhone · Chrome 132",
    ],
    ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15) Version/17.2 Safari/605.1", "iPad · Safari 17", 5],
    ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15) Version/17.2 Safari/605.1", "Mac · Safari 17"],
    [
      "Mozilla/5.0 (Windows NT 10.0; Win64) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0",
      "Windows 电脑 · Edge 131",
    ],
    ["Mozilla/5.0 (X11; Linux x86_64) Firefox/130.0", "Linux 电脑 · Firefox 130"],
    ["Mozilla/5.0 (Android; ModelX; wv) Chrome/131 Mobile MicroMessenger/8.0.4", "Android 手机 · 微信 8"],
    ["unknown client 12345678", "网页浏览器"],
  ];
  for (const [userAgent, expected, maxTouchPoints = 0] of cases)
    assert.equal(deviceLabel({ userAgent, maxTouchPoints }), expected);
});

test("复用有效设备，失效编号只换一次，不重试密码错误、超额或网络异常", async () => {
  const { withSavedDevice } = await import("../src/lib/device.ts");
  const { ApiError } = await import("../src/lib/api.ts");
  const id = "560761c1-8caa-4583-a32b-ffe9b4392659";
  assert.equal(await withSavedDevice(id, async (saved) => saved), id);
  for (const key of [null, "", "invalid", "00000000-0000-0000-0000-000000000000"])
    assert.equal(await withSavedDevice(key, async (saved) => saved), undefined);
  const old = new ApiError(409, "STATE_CONFLICT", "", 0);
  const calls = [];
  await withSavedDevice(id, async (saved) => {
    calls.push(saved);
    if (saved) throw old;
  });
  assert.deepEqual(calls, [id, undefined]);
  for (const failure of [
    old,
    new ApiError(401, "UNAUTHENTICATED", "", 0),
    new ApiError(429, "LIMIT", "", 0),
    new TypeError("offline"),
  ]) {
    let count = 0;
    await assert.rejects(
      withSavedDevice(id, async () => {
        count++;
        throw failure;
      }),
      failure,
    );
    assert.equal(count, failure === old ? 2 : 1);
  }
});
