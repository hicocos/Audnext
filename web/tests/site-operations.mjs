import assert from "node:assert/strict";

/** Synthetic operations data. Never deliver mail or change a real server. */
export function siteOperations(id, at) {
  const signup = {
    kind: "signup",
    label: "注册验证码",
    subject: "验证邮箱",
    body: "注册验证码为 {{code}}",
    default_subject: "验证邮箱",
    default_body: "注册验证码为 {{code}}",
    customized: false,
    variables: ["code"],
    samples: { code: "123456" },
  };
  const mail = {
    enabled: true,
    registration_email_required: true,
    email_filter: { enabled: false, mode: "allowlist", keywords: "" },
    from_address: "listen@example.org",
    host: "smtp.example.org",
    port: 465,
    security: "tls",
    auth: true,
    username: "listen@example.org",
    password_set: true,
  };
  let failList = true;
  let failSave = true;
  let price = 3;
  let rewards;
  const feedback = {
    feedback_id: id(87),
    item_id: id(81),
    status: "open",
    category: "playback",
    revision: 1,
    title: "桃花源记",
    message: "第二章播放卡顿",
    created_at: at,
    updated_at: at,
    source: "user",
  };
  function respond(path, query, method, body, reply) {
    switch (path) {
      case "/admin/smtp":
        if (method === "PUT") {
          assert.equal(Object.hasOwn(body, "password"), false);
          Object.assign(mail, body);
        }
        return reply(mail);
      case "/admin/mail-templates":
        return reply({ items: [signup] });
      case "/admin/plugins":
        return reply({
          items: [
            { id: "audiobookshelf", enabled: true },
            { id: "avatar-search", enabled: false },
          ],
        });
      case "/admin/plugin-packages":
        return reply({ items: [] });
      case "/admin/membership-points/overview":
        return reply({
          day: "2026-03-08",
          checkins: 12,
          listening: 8,
          awarded: 56,
          redeemed: 35,
          renewed_days: 7,
          active: 18,
          permanent: 6,
          expiring: 3,
          grace: 1,
        });
      case "/admin/membership-points/policy":
        if (method === "PUT") {
          if (failSave) {
            failSave = false;
            return reply({ code: "SERVICE_UNAVAILABLE" }, 503);
          }
          price = body.points_per_day;
          rewards = body.rewards;
        }
        return reply({ enabled: true, points_per_day: price, rewards });
      case "/admin/feedback":
        if (failList) {
          failList = false;
          return reply({ items: [] }); // a valid JSON envelope but the wrong contract
        }
        if (query.has("item_id") && query.get("item_id") !== feedback.item_id) return reply([]);
        if (query.has("q") && !feedback.message.includes(query.get("q"))) return reply([]);
        return reply([feedback]);
      default:
        return false;
    }
  }

  async function test({ page, button, go, check, text, last }) {
    const widths = [320, 390, 1024];
    await go("admin/feedback");
    await page.getByText(/列表格式异常/).waitFor();
    await button("重试").click();
    await page.getByText(/第二章播放卡顿/).waitFor();
    const search = page.getByRole("searchbox", { name: "搜索反馈" });
    await search.fill("卡顿");
    await search.press("Enter");
    await page.getByRole("combobox", { name: "反馈分类" }).selectOption("playback");
    await check("反馈列表异常恢复和关键词组合筛选", widths);
    assert.equal(last("/admin/feedback").query.get("category"), "playback");
    assert.equal(last("/admin/feedback").query.get("q"), "卡顿");
    await search.fill("未匹配书名");
    await text("没有匹配的反馈。");
    await button("查看全部反馈").click();
    await page.getByText(/第二章播放卡顿/).waitFor();
    assert.equal(await search.inputValue(), "");
    await Promise.all([
      page.waitForResponse((r) => new URL(r.url()).searchParams.get("item_id") === feedback.item_id),
      search.fill(feedback.item_id),
    ]);
    assert.equal(last("/admin/feedback").query.has("q"), false);

    await go("admin/points");
    const rate = page.getByRole("spinbutton", { name: "每天所需积分" });
    await rate.fill("0");
    assert.equal(await rate.getAttribute("aria-invalid"), "true");
    assert(await button("保存积分策略").isDisabled());
    await rate.fill("8");
    await text("240 分");
    await button("保存积分策略").click();
    await page.getByRole("alert").filter({ hasText: "服务暂不可用" }).waitFor();
    assert.equal(await rate.inputValue(), "8");
    await check("积分变更预览与失败保留输入", widths);
    await button("保存积分策略").click();
    await button("撤销修改").waitFor({ state: "detached" });
    assert.equal(price, 8);
    await page.getByRole("button", { name: /听书挑战/ }).click();
    await text("57 分");
    await button("续期优惠").click();
    const discount = page.getByRole("spinbutton", { name: "月卡减免" });
    await discount.fill("91");
    assert(await button("保存积分策略").isDisabled());
    await discount.fill("20");
    await discount.blur();
    // Start the responsive comparison at the top after editing a field far down the page.
    await page.evaluate(() => window.scrollTo(0, 0));
    await check("听书奖励和会员续期优惠", widths);
    await button("保存积分策略").click();
    await button("撤销修改").waitFor({ state: "detached" });
    assert.equal(rewards.month_discount, 20);
    assert.equal(rewards.weekly_bonus, 10);

    await go("admin/mail");
    const email = page.getByRole("switch", { name: "注册时验证邮箱" });
    const sender = page.getByRole("switch", { name: "启用邮件发送服务" });
    await email.waitFor();
    assert(await sender.isDisabled());
    await email.click();
    assert(await sender.isEnabled());
    assert(await button("发送测试邮件").isDisabled());
    await check("邮件验证依赖和保存前禁用试发", widths);
    await button("保存 SMTP 配置").click();
    await button("撤销修改").waitFor({ state: "detached" });
    assert(await button("发送测试邮件").isEnabled());
    assert.equal(mail.registration_email_required, false);
    const filter = page.getByRole("switch", { name: "用户邮箱限制" });
    const keywords = page.getByRole("textbox", { name: "限制关键词" });
    await filter.click();
    assert.equal(await button("白名单").getAttribute("aria-pressed"), "true");
    await keywords.fill(" ， \n,");
    assert(await button("保存 SMTP 配置").isDisabled());
    await keywords.fill("@gmail.com\n@outlook.com");
    await check("用户邮箱白名单与限制关键词", widths);
    await button("邮件模板").click();
    await button("发信设置").click();
    assert.equal(await keywords.inputValue(), "@gmail.com\n@outlook.com");
    await button("黑名单").click();
    await keywords.fill("123123@,temporary");
    await button("保存 SMTP 配置").click();
    await button("撤销修改").waitFor({ state: "detached" });
    assert.deepEqual(mail.email_filter, { enabled: true, mode: "blocklist", keywords: "123123@,temporary" });
    await filter.click();
    assert.equal(await keywords.count(), 0);
    await button("撤销修改").click();
    assert.equal(await button("黑名单").getAttribute("aria-pressed"), "true");
    assert.equal(await keywords.inputValue(), "123123@,temporary");
    await button("邮件模板").click();
    await text("编辑邮件模板");
    await check("注册验证码模板", widths);

    await go("admin/plugins");
    const plugin = page.getByRole("searchbox", { name: "搜索插件" });
    await plugin.fill("没有这个插件");
    await button("查看全部插件").click();
    await text("Audiobookshelf 协议兼容层");
    assert.equal(await plugin.inputValue(), "");
    await check("插件搜索和空结果恢复", widths);
  }
  return { respond, test };
}
