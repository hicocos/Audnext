import assert from "node:assert/strict";

export function telegramDemo(site) {
  const defaults = {
    columns: 2,
    buttons: [
      ["register", "注册新账号", true, "primary"],
      ["bind", "绑定已有账号", true],
      ["account", "我的账号", true, "primary"],
      ["checkin", "每日签到", false, "success"],
      ["listening", "听书任务"],
      ["renew", "积分续期"],
      ["report", "听书周报"],
      ["discover", "随机听一本"],
      ["quiz", "猜书挑战"],
      ["remind", "到期提醒"],
      ["feedback", "消息与反馈"],
      ["help", "公告与帮助"],
      ["site", "打开网站", true],
    ].map(([id, label, enabled = false, style = "plain"]) => ({ id, label, enabled, style })),
    links: [],
    welcome: "欢迎来到 {站名}\n请选择注册或绑定。",
    greeting: "{站名}\n已绑定  {用户名}",
    help: "{站名}\n{公告}\n{帮助}\n{联系方式}",
    reminder: "{用户名}，你的 {站名} 会员将在 {到期时间} 到期。\n如需继续收听，请及时续期。",
    lead_days: 3,
    hour: 9,
    end_hour: 21,
    plans: [7, 30, 365],
    quiz_mode: "mixed",
    quiz_rounds: 3,
  };
  return {
    subscribed: 0,
    defaults,
    menu: structuredClone(defaults),
    context: {
      site,
      checkin_challenge: false,
      points: {
        enabled: false,
        points_per_day: 10,
        rewards: {
          checkin_points: 2,
          streak_bonus: 4,
          listen_minutes: 5,
          listen_points: 2,
          weekly_bonus: 10,
          week_discount: 0,
          month_discount: 20,
          year_discount: 30,
        },
      },
    },
  };
}

export async function testMenu({ page, button, check, published }) {
  const toggle = (name) => page.getByRole("switch", { name, exact: true });
  const field = (name) => page.getByLabel(name, { exact: true });
  await button("菜单与玩法").click();
  await toggle("每日签到").waitFor();
  assert(await button("保存设置").isDisabled());
  assert.equal(await toggle("绑定已有账号").count(), 0);
  await button("听书互动").click();
  assert.equal(await toggle("听书周报").getAttribute("aria-checked"), "true");
  await check("Telegram 可选玩法与积分联动", [320, 390, 768, 1024, 1280]);
  assert.equal(await button("预览 · 每日签到").count(), 0);
  await button("预览 · 听书周报").click();
  await page.locator(".tg-bubble").filter({ hasText: "累计收听" }).waitFor();
  await button("预览 · 返回菜单").click();
  await page.getByRole("button", { name: /^编辑\s*猜书挑战/ }).click();
  await field("出题线索").selectOption("narrators");
  await field("每局题数").selectOption("1");
  await button("预览 · 猜书挑战").click();
  await page.locator(".tg-bubble").filter({ hasText: "演播者" }).waitFor();
  await button("预览 · A").click();
  await page.locator(".tg-bubble").filter({ hasText: "答对 1 / 1 题" }).waitFor();
  await button("预览 · 返回菜单").click();
  await button("单列").click();
  await page.getByRole("button", { name: /^编辑\s*随机听一本/ }).click();
  await field("随机听一本的按钮名称").fill("来本好书");
  await button("绿色").click();
  await button("上移随机听一本").click();
  const updated = button("预览 · 来本好书");
  assert.equal(await updated.getAttribute("data-style"), "success");
  assert.equal(await page.locator(".tg-keyboard").getAttribute("data-columns"), "1");
  await page.getByRole("button", { name: /^编辑\s*积分续期/ }).click();
  await button("添加方案").click();
  await field("方案 4 天数").fill("30");
  assert(await button("保存设置").isDisabled());
  await field("方案 4 天数").fill("90");
  await button("添加链接").click();
  await field("链接 1网址").fill("javascript:alert(0)");
  assert(await button("保存设置").isDisabled());
  await field("链接 1网址").fill("https://example.org/community");
  await field("链接 1可见范围").selectOption("guest");
  await button("预览 · 读者社群").waitFor();
  await button("已绑定").click();
  assert.equal(await button("预览 · 读者社群").count(), 0);
  await check("Telegram 按钮、方案与自定义链接", [320, 768, 1280]);
  await button("消息与提醒").click();
  await button("个人菜单").click();
  await field("个人菜单文案").fill("欢迎你，");
  await button("插入用户名").click();
  assert.equal(await field("个人菜单文案").inputValue(), "欢迎你，{用户名}");
  await page.locator(".tg-bubble").filter({ hasText: "欢迎你，Momo_08" }).waitFor();
  await toggle("允许读者订阅").click();
  await field("到期提醒文案").fill("请记得续期");
  assert(await button("保存设置").isDisabled());
  await button("插入到期时间").click();
  await field("提前天数").fill("5");
  await field("结束时间").selectOption("8");
  assert(await button("保存设置").isDisabled());
  await field("结束时间").selectOption("19");
  assert.equal(published.length, 0);
  await check("Telegram 消息变量与提醒时段", [320, 390, 768, 1280]);
  await page.setViewportSize({ width: 320, height: 610 });
  await button("预览").click();
  await page.getByRole("dialog", { name: "菜单体验" }).waitFor();
  await check("Telegram 手机私聊预览", [320, 390]);
  await page.keyboard.press("Escape");
  await button("保存设置").click();
  await page.getByText("已保存菜单，机器人仍处于关闭状态").waitFor();
  assert.equal(published.length, 1);
  const [{ menu, revision }] = published;
  assert.equal(revision, 1);
  assert.equal(menu.columns, 1);
  assert.equal(menu.greeting, "欢迎你，{用户名}");
  assert.equal(menu.reminder, "请记得续期{到期时间}");
  assert.equal(menu.lead_days, 5);
  assert.equal(menu.end_hour, 19);
  assert.deepEqual(menu.plans, [7, 30, 365, 90]);
  assert.equal(menu.buttons.find((b) => b.id === "discover").label, "来本好书");
  assert(
    menu.buttons.findIndex((b) => b.id === "discover") < menu.buttons.findIndex((b) => b.id === "report"),
  );
  assert.equal(menu.links[0].audience, "guest");
  await button("恢复全部默认").click();
  await button("应用到草稿").click();
  await button("放弃修改").click();
  assert.equal(await field("提前天数").inputValue(), "5");
  await button("连接与绑定").click();
  assert.equal(await toggle("强制绑定 Telegram").getAttribute("aria-checked"), "false");
}
