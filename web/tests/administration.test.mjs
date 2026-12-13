import test from "node:test";
import assert from "node:assert/strict";
import { adminLibraries, operationLibraries, jobProgress, jobTitle } from "../src/lib/admin.ts";
import {
  changedRights,
  closurePending,
  freshMember,
  rightsFor,
  updateRights,
  personalRights,
  groupRights,
  groupGrant,
  readerGroup,
  describeRights,
  applyGroupRights,
} from "../src/lib/grants.ts";
import { emailFilterProblem, previewMail, templateProblem } from "../src/lib/mail.ts";
import { buildOverrides, validateMetadata } from "../src/lib/metadata.ts";
import { auditTitle } from "../src/lib/audit.ts";
import { itemHealth, chooseLibrary } from "../src/lib/op-items.ts";
import { changes, reconcileRules } from "../src/lib/rules.ts";

test("书库分页分别遵守管理员的不透明游标和运营员的末行编号", async () => {
  const libraries = Array.from({ length: 104 }, (_, n) => ({ library_id: String(n) }));
  const adminPaths = [];
  const admin = await adminLibraries(async (path) => {
    adminPaths.push(path);
    return adminPaths.length === 1
      ? { items: libraries.slice(0, 100), next_cursor: "a/b=" }
      : { items: libraries.slice(100), next_cursor: null };
  });
  assert.deepEqual(admin, libraries);
  assert.deepEqual(adminPaths, ["/admin/libraries?limit=100", "/admin/libraries?limit=100&cursor=a%2Fb%3D"]);
  const paths = [];
  const ops = await operationLibraries(async (path) => {
    paths.push(path);
    return paths.length === 1 ? libraries.slice(0, 100) : libraries.slice(100);
  });
  assert.deepEqual(ops, libraries);
  assert.deepEqual(paths, ["/operations/libraries", "/operations/libraries?after=99"]);
  await assert.rejects(
    adminLibraries(async () => ({ items: [], next_cursor: "same" })),
    /未更新/,
  );
  await assert.rejects(
    operationLibraries(async () => libraries.slice(0, 100)),
    /未更新/,
  );
});

test("去除阅读会清除收听与下载，保留单独授予的编辑和发布权", () => {
  const before = rightsFor({
    can_read: true,
    can_manage: true,
    can_play: null,
    can_edit: null,
    can_publish: false,
    download_group_member: true,
  });
  assert.deepEqual(before, { read: true, manage: true, play: true, edit: true, publish: false, group: true });
  const after = updateRights(before, "read", false);
  assert.deepEqual(after, {
    read: false,
    play: false,
    group: false,
    manage: true,
    edit: true,
    publish: false,
  });
  assert.deepEqual(changedRights(before, after), { grant: true, group: false });
  assert.deepEqual(updateRights(after, "group", true), after);
  assert.deepEqual(updateRights(after, "play", true), after);
  assert.deepEqual(changedRights({ ...before, group: false }, before), { grant: false, group: true });
});

test("精确匹配用户编号，能从同名搜索第二页取得新状态", async () => {
  const first = Array.from({ length: 50 }, (_, n) => ({ username: "reader" + n, user_id: String(n) }));
  const target = { username: "reader", user_id: "last", closure_requested_at: "2026-01-11" };
  const result = await freshMember(async (path) => (path.includes("after=49") ? [target] : first), target);
  assert.equal(result, target);
  assert(closurePending(target));
  assert(!closurePending({ ...target, closure_decided_at: "2026-01-12" }));
});

test("设置有版本冲突时仅合入本地改动，保留不相交的线上新值", () => {
  const base = {
    name: "原站名",
    announcement: "",
    contact: "",
    help: "",
    version: 1,
    default_group_id: "default",
  };
  const draft = { ...base, announcement: "新公告", name: "我的站名", contact: "邮箱" };
  const latest = { ...base, name: "另一站名", contact: "邮箱", help: "说明", version: 2 };
  const { merged, conflicts } = reconcileRules(base, draft, latest);
  assert.deepEqual(conflicts, ["name"]);
  assert.deepEqual(merged, { ...latest, announcement: "新公告", name: "我的站名" });
  assert.deepEqual(changes(latest, merged).sort(), ["announcement", "name"]);
  assert.deepEqual(changes(base, { ...base, version: 3 }), []);
  assert.deepEqual(changes(base, { ...base, default_group_id: "family" }), ["default_group_id"]);
  assert.deepEqual(changes(base, { ...base, scanner_parse_subtitle: true }), ["scanner_parse_subtitle"]);
});

test("书目覆盖的写入字段与解锁字段不同，空简介提交 null", () => {
  const lock = (value) => ({ action: "lock", value });
  const body = buildOverrides({
    title: lock("  边城 "),
    authors: lock("沈从文\r\n沈从文\n"),
    narrators: lock("甲\n 乙"),
    description: lock(" "),
    aliases: { action: "keep", value: "别名" },
    series: { action: "clear", value: "撤销的系列" },
  });
  assert.deepEqual(body, {
    fields: { title: "边城", author_names: ["沈从文"], narrator_names: ["甲", "乙"], description: null },
    clear_overrides: ["series"],
  });
  assert.equal(validateMetadata(body.fields), "");
  assert.match(validateMetadata({ tags: ["长".repeat(129)] }), /128/);
  assert.match(validateMetadata({ title: " " }), /书名/);
  assert.match(validateMetadata({ author_names: Array(65).fill("a") }), /64/);
  assert.equal(validateMetadata({ title: "🌿".repeat(512) }), "");
});

test("管理端区别无录音版本、故障和可用媒体，任务时长按毫秒显示", () => {
  assert.equal(itemHealth({ health: "available", has_audio: false }), "暂无录音");
  assert.equal(itemHealth({ health: "invalid", has_audio: false }), "文件无效");
  assert.equal(itemHealth({ health: "available", has_audio: true }), "媒体可用");
  assert.equal(itemHealth({ health: "processing", media_version_id: null, scan_state: null }), "暂无录音");
  assert.equal(jobProgress({ processed: 1500, total: 76000, unit: "milliseconds" }), "0:01 / 1:16");
});

test("邮箱限制接受逗号或换行，启用时须有可用的关键词", () => {
  const check = (keywords, enabled = true) => emailFilterProblem({ enabled, keywords, mode: "allowlist" });
  assert.equal(check("", false), "");
  assert.equal(check(" @gmail.com, @outlook.com，123123@\r\nfoo+bar"), "");
  assert.match(check(" ,， \n"), /至少/);
  assert.match(check("a b"), /空白/);
  assert.match(check("我".repeat(85)), /254/);
  assert.match(check("a,".repeat(2001)), /4,000/);
});

test("验证码必须出现在正文中，邮件变量只替换一次", () => {
  const vars = ["name", "code"];
  const problem = (subject, body) => templateProblem("verify", vars, subject, body);
  assert.match(problem("{{code}}", "请完成验证"), /正文/);
  assert.match(problem("主题\n换行", "{{code}}"), /特殊字符/);
  assert.match(problem("理想", "{{code}} {{"), /成对/);
  assert.match(problem("提交", "{{code}} {{unknown}}"), /不支持/);
  assert.equal(problem("提交", "{{name}}\n{{code}}"), "");
  assert.equal(
    previewMail("{{name}}，{{code}}。{{other}}", { name: "{{code}}", code: "12345" }),
    "{{code}}，12345。{{other}}",
  );
});

test("按组发邀请只允许普通读者组，不能带下载、发布、编辑和管理权限", () => {
  const ordinary = groupGrant("one", rightsFor({ can_read: true }));
  assert(readerGroup({ grants: [ordinary, { ...ordinary, library_id: "two", play: false }] }));
  assert.equal(readerGroup({ grants: [] }), false);
  assert.equal(readerGroup({ is_default: true, grants: [] }), true);
  for (const key of ["edit", "manage", "download", "publish"]) {
    assert.equal(readerGroup({ grants: [ordinary, { ...ordinary, [key]: true }] }), false);
  }
  assert.equal(describeRights(groupRights(ordinary)), "浏览、收听");
  assert.equal(describeRights(groupRights({ ...ordinary, download: true })), "浏览、收听、下载");
});
test("个人授权不能混入组权限，仍兼容旧账号响应", () => {
  const grants = [{ library_id: "one", can_read: true, can_edit: true, can_play: true }];
  const individual_grants = [{ library_id: "one", can_read: true, can_edit: false, can_play: false }];
  assert.equal(personalRights({ grants, individual_grants }, "one").edit, false);
  assert.equal(personalRights({ grants, individual_grants }, "one").play, false);
  assert.equal(personalRights({ grants, individual_grants: [] }, "one").read, false);
  assert.equal(personalRights({ grants }, "one").edit, true);
});

test("批量设置按选中的书库更新，保留其他配置和原来的顺序", () => {
  const read = rightsFor({ can_read: true });
  const operator = { ...read, manage: true, edit: true, publish: true };
  const grants = [groupGrant("a", operator), groupGrant("b", operator)];
  const edited = applyGroupRights(grants, new Set(["c", "b", "d", "b"]), read);
  assert.deepEqual(edited, [grants[0], groupGrant("b", read), groupGrant("c", read), groupGrant("d", read)]);
  assert.deepEqual(grants, [groupGrant("a", operator), groupGrant("b", operator)]);
  assert.equal(edited[0], grants[0]);
  assert.equal(readerGroup({ grants: edited }), false);
  assert.equal(readerGroup({ grants: applyGroupRights(edited, new Set(["a"]), read) }), true);
});

test("区分后台自动扫描、无变化的扫描和手动任务", () => {
  assert.equal(jobTitle({ type: "scan" }), "书库扫描");
  assert.equal(jobTitle({ type: "scan", automatic: true }), "自动扫描");
  assert.equal(jobTitle({ type: "scan", automatic: true, unchanged: true }), "自动扫描 · 无变化");
  assert.equal(jobTitle({ type: "catalog_batch" }), "批量标签");
});

test("管理书目时，站内链接优先，其余默认进入有内容的在线书库", () => {
  const libraries = [
    { library_id: "a", availability: "online", item_count: 0 },
    { library_id: "b", availability: "offline", item_count: 12 },
    { library_id: "c", availability: "online", item_count: 2 },
  ];
  assert.equal(chooseLibrary(libraries, "").library_id, "c");
  assert.equal(chooseLibrary(libraries, "a").library_id, "a");
  assert.equal(chooseLibrary(libraries.slice(0, 2), "missing").library_id, "b");
  assert.equal(chooseLibrary([], "a"), undefined);
});

test("重点日志汇总批次，兼容旧邀请和未识别操作", () => {
  assert.equal(auditTitle({ action: "invite_created", details: { quantity: 12 } }), "批量签发 12 份邀请");
  assert.equal(auditTitle({ action: "invite_created", details: {} }), "签发邀请");
  assert.equal(
    auditTitle({ action: "access_members_changed", details: { added: [1, 2], removed: [3] } }),
    "加入 2 人、移出 1 人",
  );
  assert.equal(auditTitle({ action: "future", details: {} }), "future");
});
