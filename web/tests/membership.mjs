import assert from "node:assert/strict";

export async function testMembership({ page, go, button, text, check, id }) {
  const pattern = "**/api/v1/me/*";
  const progress = {
    day: "2026-03-06",
    checked_in: false,
    streak: 6,
    listened_ms: 19 * 60000,
    week: [1, 2, 3, 4],
    listening_claimed: false,
    listening_days: 6,
  };
  const membership = {
    enabled: true,
    points_per_day: 10,
    balance: 300,
    items: [],
    rewards: {
      checkin_points: 2,
      streak_bonus: 8,
      listen_minutes: 30,
      listen_points: 5,
      weekly_bonus: 10,
      week_discount: 5,
      month_discount: 10,
      year_discount: 20,
    },
    progress,
    membership_status: "active",
    membership_expires_at: "2028-04-04T00:00:00Z",
    grace_ends_at: "2028-04-11T00:00:00Z",
  };
  const path = "/api/v1/me/membership-points";
  let claims = 0;
  let admin = true;
  const profile = "**/api/v1/me";
  async function reader(route) {
    return route.fulfill({
      json: {
        username: "testreader",
        administrator: false,
        can_operate: false,
        can_scan: false,
        avatar_id: null,
        limits: {},
        preferences: { theme: "system", font_size: 150 },
      },
    });
  }
  async function handler(route) {
    const req = route.request(),
      url = new URL(req.url());
    if (url.pathname === path)
      return route.fulfill({
        json: admin
          ? {
              ...membership,
              membership_status: "permanent",
              membership_expires_at: null,
              progress: undefined,
              balance: 0,
            }
          : membership,
      });
    if (url.pathname === "/api/v1/me/email")
      return route.fulfill({
        json: { email: null, pending_email: null, enabled: false, delivery_available: false },
      });
    if (url.pathname === "/api/v1/me/renew-membership") {
      assert.deepEqual(req.postDataJSON(), { days: 30, max_points: 270 });
      return route.fulfill({
        json: {
          idempotency_key: id(893),
          kind: "renew",
          days: 30,
          delta: -270,
          balance_after: 55,
          membership_expires_at: "2028-05-04T00:00:00Z",
          grace_ends_at: "2028-05-11T00:00:00Z",
          created_at: "2026-03-06T09:00:00Z",
        },
      });
    }
    return route.fallback();
  }
  async function claim(route) {
    const req = route.request();
    assert.equal(req.method(), "POST");
    const kind = claims === 0 ? "checkin" : "listening";
    assert.deepEqual(req.postDataJSON(), { task: kind, day: progress.day });
    claims++;
    const delta = kind === "checkin" ? 10 : 15;
    membership.balance += delta;
    if (kind === "checkin") Object.assign(progress, { checked_in: true, streak: 7 });
    else Object.assign(progress, { listening_claimed: true, week: [1, 2, 3, 4, 5], listening_days: 7 });
    membership.items.unshift({
      kind,
      delta,
      balance_after: membership.balance,
      reason: "达标奖励",
      created_at: "2026-03-06T08:30:00Z",
      idempotency_key: id(890 + claims),
    });
    return route.fulfill({ json: membership });
  }
  const endpoint = "**" + path + "/claim";
  await page.route(pattern, handler);
  await page.route(endpoint, claim);
  try {
    await go("reader/personal");
    await text("每周最多 67 分");
    assert.equal(await page.getByRole("region", { name: "积分任务" }).count(), 0);
    assert.equal(await button("积分续期").count(), 0);
    await check("管理员可以预览读者奖励", [320, 390, 1024]);
    await button("积分规则").click();
    const rules = page.getByRole("dialog", { name: "积分规则" });
    await rules.getByText("270 分", { exact: true }).waitFor();
    await rules.getByText("每周听书领奖 5 天", { exact: true }).waitFor();
    await check("积分规则和折后费用", [320, 390, 1024]);
    await button("关闭弹窗").click();
    admin = false;
    await page.route(profile, reader);
    await page.reload();
    await button("签到 +10 分").waitFor();
    await text("还可得 25 分");
    await page.getByText(/再听 11 分钟/).waitFor();
    assert.equal(await page.getByRole("button", { name: /^领取/ }).count(), 0);
    progress.listened_ms = 30 * 60000;
    await page.evaluate(() => window.dispatchEvent(new CustomEvent("audnext:progress-saved")));
    await button("领取 +15 分").waitFor();
    await check("读者任务及连签和听书奖励", [320, 390, 1024]);
    await button("签到 +10 分").click();
    await button("已签到").waitFor();
    assert(await button("已签到").isDisabled());
    await text("还可得 15 分");
    await button("领取 +15 分").click();
    await button("已领取").waitFor();
    assert(await button("已领取").isDisabled());
    assert.equal(claims, 2);
    await text("已全部领取");
    await text("入耳");
    await text("325 分");
    await button("积分续期").click();
    await page.getByRole("button", { name: /月卡 · 30 天/ }).click();
    await check("同屏续期", [320, 390, 1024]);
    await button("核对续期费用").click();
    await page.getByText(/最多扣除 270 分/).waitFor();
    await button("确认扣分并续期").click();
    await text("55 分");
    await page.getByText("积分明细", { exact: true }).click();
    await text("积分续期 · 30 天");
    await check("任务入账、勋章和折后续期账单", [320, 390, 1024]);
    membership.membership_status = "permanent";
    membership.membership_expires_at = null;
    await page.reload();
    await text("长期有效 · 无需续期");
    await button("已签到").waitFor();
    assert.equal(await button("积分续期").count(), 0);
    membership.enabled = false;
    await button("刷新积分").click();
    await page.getByText("积分已关闭。", { exact: true }).waitFor();
    assert.equal(await button("积分规则").count(), 0);
    assert.equal(await button("已签到").count(), 0);
  } finally {
    await page.unroute(profile, reader);
    await page.unroute(pattern, handler);
    await page.unroute(endpoint, claim);
    await page.reload();
  }
}
