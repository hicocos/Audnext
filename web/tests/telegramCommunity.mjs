import assert from "node:assert/strict";
export async function testCommunity({ page, button, check, get }) {
  const field = (name) => page.getByLabel(name, { exact: true });
  const toggle = (name) => page.getByRole("switch", { name, exact: true });
  const before = get().revision;
  await button("频道与群组").click();
  assert.equal(await toggle("必须加入频道").getAttribute("aria-checked"), "false");
  await toggle("必须加入频道").click();
  await field("频道标识").fill("@news");
  await toggle("必须加入群组").click();
  await field("群组标识").fill("-1006000001234");
  await field("群组加入链接").fill("https://t.me/+fixture_12345678");
  await field("加入提示").fill("欢迎加入书友群");
  await toggle("发送冻结提醒").click();
  await toggle("宽限期后自动删除账号").click();
  assert.equal(await field("宽限期（天）").inputValue(), "7");
  await field("宽限期（天）").fill("91");
  assert(await button("保存加入规则").isDisabled());
  await field("宽限期（天）").fill("14");
  await button("检查权限").click();
  await page.getByText("书友群 · 管理员权限正常").waitFor();
  assert.equal(get().revision, before);
  await check("频道和私密群组加入验证", [320, 390, 768, 1280]);
  await button("菜单与玩法").click();
  await button("频道与群组").click();
  assert.equal(await field("群组标识").inputValue(), "-1006000001234");
  await button("保存加入规则").click();
  await page.getByRole("dialog", { name: "确认开启自动删除？" }).waitFor();
  await button("取消").click();
  assert.equal(get().revision, before);
  await button("保存加入规则").click();
  await button("确认规则及删除期限").click();
  await page.getByText("已生效 · 频道和群组").waitFor();
  assert.equal(get().community.delete_after_days, 14);
  assert.equal(get().community.channel.chat_id, -1004000001234);
  assert.equal(await field("频道标识").inputValue(), "-1004000001234");
  assert.equal(
    await page.getByRole("link", { name: "查看冻结账号" }).getAttribute("href"),
    "#/admin/users?status=telegramCommunity",
  );
  await toggle("必须加入频道").click();
  await toggle("必须加入群组").click();
  await button("保存加入规则").click();
  await page.getByText("未开启", { exact: true }).waitFor();
  assert.equal(get().community.delete_after_days, null);
  assert.equal(get().community.notify, false);
  assert.equal(get().enabled, true);
  await button("连接与绑定").click();
}
