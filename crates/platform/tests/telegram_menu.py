"""End-to-end private menu tests using a disposable PostgreSQL cluster and the local Bot API."""

import re
from copy import deepcopy


def check_menu(req, sql, tg, operator, linked, button, keyboard, chat):
    base = "/api/v1/admin/telegram"
    endpoint = base + "/menu"
    wallet = "/api/v1/me/membership-points"
    preferences = "/api/v1/me/telegram"

    def state():
        return req(base, operator)

    def change(menu, status=200, who=operator, revision=None, **kwargs):
        revision = revision if revision is not None else state()["revision"]
        return req(endpoint, who, method="PUT", body={"revision": revision, "menu": menu}, status=status, **kwargs)

    def feature(menu, name):
        return next(b for b in menu["buttons"] if b["id"] == name)

    def buttons(card):
        return [b["text"] for row in keyboard(card) for b in row]

    def click(card, label, expected):
        return tg.press(button(card, label), expected)

    def balance():
        return req(wallet, linked)["balance"]

    before = state()
    defaults = before["defaults"]
    assert before["menu"] == defaults and before["subscribed"] == 0
    assert not before["context"]["points"]["enabled"]
    assert [b["id"] for b in defaults["buttons"] if b["enabled"]] == ["register", "bind", "account", "site"]
    req(preferences, status=401)
    req(preferences, operator, status=403)
    profile = req(preferences, linked)
    assert profile["schedule"] is None and not profile["subscribed"]
    assert set(profile) == {"username", "registered_at", "revision", "schedule", "subscribed"}
    assert profile["username"] == before["username"] and str(chat) not in str(profile)
    req(preferences, linked, body={"revision": profile["revision"], "subscribed": True}, method="PUT", status=409)
    initial = tg.ask("/start", "已绑定")
    assert buttons(initial) == ["我的账号", "打开网站"]
    profile = click(initial, "我的账号", "长期有效")
    assert "已用设备" in profile["text"] and "积分余额" not in profile["text"]
    assert button(profile, "设备安全", "url").endswith("/reader/personal?tab=security")
    dry_runs = tg.calls.count("getMe")
    change(defaults, 403, who=linked)
    change(defaults, 403, headers={"Origin": "https://unrelated.invalid"})
    change(dict(defaults, arbitrary=True), 422)
    for invalid in (
        {"columns": 3},
        {"lead_days": 0},
        {"quiz_mode": "series"},
        {"quiz_rounds": 6},
        {"hour": 10, "end_hour": 10},
        {"plans": []},
        {"plans": [1, 1]},
        {"plans": [3651]},
        {"buttons": defaults["buttons"][:-1] + [defaults["buttons"][0]]},
        {"welcome": "{用户名}"},
        {"help": "{公告}" * 5},
        {"greeting": "{密码}"},
        {"reminder": "没有到期时间"},
        {"welcome": "a" * 401},
    ):
        assert change(dict(defaults, **invalid), 422)["code"] == "TELEGRAM_MENU_INVALID"
    bad = deepcopy(defaults)
    feature(bad, "bind")["enabled"] = False
    change(bad, 422)
    bad = deepcopy(defaults)
    feature(bad, "checkin")["label"] = "ab\ncd"
    change(bad, 422)
    link = {
        "label": "读者社群",
        "style": "plain",
        "url": "https://example.org/community",
        "audience": "member",
        "enabled": True,
    }
    for url in (
        "http://example.org",
        "https://me:pass@host.example",
        "javascript:void(0)",
        "https://127.0.0.1",
        "https://localhost/",
        "https://foo.local",
        "https://good.org\\@evil.com",
    ):
        change(dict(defaults, links=[dict(link, url=url)]), 422)
    change(dict(defaults, links=[link] * 4), 422)
    assert before["revision"] == state()["revision"]
    assert sql("SELECT count(*) FROM account_events WHERE action='telegram_menu_updated'") == "0"

    # Authoring a menu must not cancel someone else's valid binding code.
    tg.ask("/bind", "绑定码", chat + 50)
    tg.ask("/register", "邀请码", chat + 51)
    menu = deepcopy(defaults)
    for b in menu["buttons"]:
        b["enabled"] = b["id"] != "register"
    feature(menu, "account").update(label="账户详情", style="success")
    menu["buttons"].reverse()
    menu.update(
        columns=1,
        greeting="你好，{用户名}\n积分 {积分}\n{到期时间}",
        links=[link],
        help="欢迎来到 {站名}\n{公告}",
        plans=[7, 30, 90],
        lead_days=2,
        hour=0,
        end_hour=24,
        reminder="会员温馨提示  {用户名} · {到期时间}",
    )
    configured = change(menu)
    assert configured["menu"] == menu and configured["enabled"] and configured["readable"]
    assert configured["revision"] == before["revision"] + 1 and tg.calls.count("getMe") == dry_runs
    change(defaults, 409, revision=before["revision"])
    assert state()["menu"] == menu
    assert sql("SELECT count(*) FROM telegram_registrations WHERE stage='bind'") == "1"
    assert sql("SELECT count(*) FROM telegram_registrations WHERE stage='invite'") == "0"
    guest = tg.ask("/start register", "私聊注册已关闭", chat + 50)
    assert buttons(guest) == ["公告与帮助", "绑定已有账号"]
    tg.press(button(guest, "公告与帮助"), "欢迎来到", chat + 50)
    old = click(initial, "我的账号", "失效")
    assert "你好，reader" in old["text"] and "积分 未开放" in old["text"]
    assert all(len(row) == 1 for row in keyboard(old))
    assert all(title not in buttons(old) for title in ("每日签到", "听书任务", "积分续期", "到期提醒"))
    assert button(old, "读者社群", "url") == link["url"]
    tg.fail["sendMessage"] = (400, "BUTTON_URL_INVALID")
    fallback = tg.ask("/start", "你好，reader")
    assert "读者社群" not in buttons(fallback) and "账户详情" in buttons(fallback)
    assert all("style" not in b for line in keyboard(fallback) for b in line)
    assert keyboard(old)[-2][0] == {"text": "账户详情", "style": "success", "callback_data": button(old, "账户详情")}
    site = req("/api/v1/site")
    assert "menu" not in site and not site["telegram_registration"] and site["telegram_bot"]
    print(
        "✓ Offline menu changes, role and origin guards, complete validation, revisions, guest and member visibility.",
        flush=True,
    )

    sql("""UPDATE users SET points_balance=500,membership_expires_at=now()+interval '20 days' WHERE username='reader';
           UPDATE site_rules SET points_enabled=true,points_per_day=2,checkin_points=3,streak_bonus=4,
             listen_minutes=1,listen_points=5,weekly_bonus=10,week_discount=10,month_discount=20;
           UPDATE geetest_settings SET enabled=true,policy=jsonb_set(policy,'{scenes,checkin}','"smart"');""")
    assert state()["context"]["checkin_challenge"]
    active = tg.ask("/start", "积分 500")
    assert "到期提醒" in buttons(active)
    captcha = click(active, "每日签到", "人机验证")
    assert button(captcha, "网页签到", "url").endswith("/reader/personal")
    assert balance() == 500
    sql("UPDATE geetest_settings SET enabled=false")
    first = click(active, "每日签到", "签到成功")
    assert "获得 3 分" in first["text"] and balance() == 503
    click(active, "每日签到", "今日已签到")
    progress = req(wallet, linked)["progress"]
    assert progress["checked_in"] and progress["streak"] == 1
    claim = {"task": "checkin", "day": progress["day"]}
    assert req(wallet + "/claim", linked, body=claim)["balance"] == 503
    below = click(active, "听书任务", "再听 1 分钟")
    assert not any("领取" in name for name in buttons(below))
    sql("""WITH batch AS (
             INSERT INTO playback_batches
             SELECT user_id,gen_random_uuid(),session_id,sha256(uuid_send(session_id)),'{}'
             FROM playback_sessions p JOIN users u USING(user_id) WHERE username='reader' LIMIT 1
             RETURNING user_id,batch_id,session_id)
           INSERT INTO playback_events(user_id,event_id,batch_id,session_id,item_id,sequence,request_sha256,
                  listened_ms,entry,committed_at)
           SELECT b.user_id,gen_random_uuid(),b.batch_id,b.session_id,p.item_id,s,sha256(uuid_send(b.session_id)),
                  60000,'{}',now()-s*interval '1 day'
           FROM batch b JOIN playback_sessions p USING(session_id) CROSS JOIN generate_series(0,1) t(s);""")
    reached = click(below, "刷新进度", "已听 1 / 1 分钟")
    click(reached, "领取 5 积分", "领取成功")
    click(reached, "领取 5 积分", "已领取")
    info = req(wallet, linked)
    assert info["balance"] == 508 and info["progress"]["listening_claimed"]
    weekly = click(active, "听书周报", "累计收听 2 分钟")
    assert "共 2 天" in weekly["text"] and "山海" not in weekly["text"]
    print(
        "✓ CAPTCHA fallback, one daily reward across web and chat, accepted listening intervals and private weekly report.",
        flush=True,
    )

    # Only the granted, non-hidden, available titles should be sampled.
    sql("""INSERT INTO library_grants(library_id,user_id,can_read,can_play)
           SELECT md5('library1')::uuid,user_id,true,true FROM users WHERE username='reader'
           ON CONFLICT (library_id,user_id) DO UPDATE SET can_read=true,can_play=true;
           UPDATE catalog_items SET hidden=true WHERE library_id=md5('library1')::uuid
             AND item_id NOT IN (md5('item1')::uuid,md5('item4')::uuid,md5('item7')::uuid);
           UPDATE scan_locations SET state='missing' WHERE item_id=md5('item7')::uuid;""")
    book = click(weekly, "随机听一本", "山海")
    another = click(book, "换一本", "山海")
    targets = {button(row, "打开书籍", "url").split("/")[-1] for row in (book, another)}
    assert targets == set(sql("SELECT md5('item'||n)::uuid FROM unnest(ARRAY[1,4]) n").splitlines())
    sql("UPDATE library_grants SET can_play=false WHERE user_id=(SELECT user_id FROM users WHERE username='reader')")
    click(another, "换一本", "暂时没有")
    print("✓ Discovery respects grants, playback rights, hidden items and live catalog availability.", flush=True)

    click(active, "猜书挑战", "可用题目不足")
    sql("""UPDATE library_grants SET can_play=true WHERE user_id=(SELECT user_id FROM users WHERE username='reader');
           UPDATE catalog_items SET hidden=false WHERE library_id=md5('library1')::uuid;""")

    def answer(card):
        clue = int(re.search(r"「(?:作家|演播)(\d+)」", card["text"]).group(1))
        choices = [(k, int(n)) for k, n in re.findall(r"([ABC])\s+《山海 (\d+) 演义》", card["text"])]
        assert len(choices) == 3 and len({n for _, n in choices}) == 3
        assert all(n % 3 == 1 and n != 7 for _, n in choices)
        return next(k for k, n in choices if n == clue)

    one = click(active, "猜书挑战", "第 1 / 3 题")
    first_choice = answer(one)
    second = click(one, first_choice, "答对了")
    click(one, first_choice, "已经答过")
    third = click(second, next(k for k in "ABC" if k != answer(second)), "正确答案是")
    final = click(third, answer(third), "答对 2 / 3")
    another = click(final, "再来一局", "猜书挑战")
    sql("UPDATE library_grants SET can_play=false WHERE user_id=(SELECT user_id FROM users WHERE username='reader')")
    cleared = click(another, "A", "播放权限已变更")
    assert "山海" not in cleared["text"] and balance() == 508
    assert sql("SELECT count(*) FROM telegram_quizzes") == "0"
    print(
        "✓ Private quiz draws three distinct playable choices, consumes once and rechecks access before scoring.",
        flush=True,
    )

    plans = click(active, "积分续期", "价格已含网站折扣")
    assert buttons(plans) == ["7 天 · 13 分", "30 天 · 48 分", "90 天 · 180 分", "返回菜单"]
    offer = click(plans, "7 天", "预计剩余 495")
    assert balance() == 508
    click(offer, "取消", "已取消")
    click(offer, "确认扣除", "已失效")
    stale = click(plans, "30 天", "确认续期")
    fresh = click(plans, "7 天", "确认续期")
    click(stale, "确认扣除", "失效")
    sql("UPDATE site_rules SET points_per_day=3")
    click(fresh, "确认扣除", "价格或会员期限已变更")
    assert balance() == 508
    sql("UPDATE site_rules SET points_per_day=2")
    stale = click(plans, "7 天", "确认续期")
    sql("UPDATE telegram_renewals SET valid_until=now()-interval '1 second'")
    click(stale, "确认扣除", "已失效")
    stale = click(plans, "30 天", "确认续期")
    renewed = req("/api/v1/me/renew-membership", linked, body={"days": 7, "max_points": 13})
    assert renewed["balance_after"] == 495
    click(stale, "确认扣除", "期限已变更")
    assert balance() == 495
    offer = click(plans, "30 天", "预计剩余 447")
    click(offer, "确认扣除", "续期成功")
    click(offer, "确认扣除", "已失效")
    wallet_info = req(wallet, linked)
    assert wallet_info["balance"] == 447
    assert [i["days"] for i in wallet_info["items"] if i["kind"] == "renew"] == [30, 7]
    assert wallet_info["membership_expires_at"] != renewed["membership_expires_at"]
    assert sql("SELECT count(*) FROM telegram_renewals") == "0"
    print(
        "✓ Shared website discounts, superseded, cancelled and expired confirmations, price drift and one debit.",
        flush=True,
    )

    # No push before explicit opt-in. Re-reading settings must not send a test.
    pref = req(preferences, linked)
    assert pref["schedule"] == {"lead_days": 2, "hour": 0, "end_hour": 24}
    opt_in = {"revision": pref["revision"], "subscribed": True}
    req(preferences, linked, method="PUT", body=dict(opt_in, user_id="someone"), status=422)
    req(preferences, linked, method="PUT", body=dict(opt_in, chat_id=chat), status=422)
    req(preferences, linked, method="PUT", body=dict(opt_in, revision=pref["revision"] - 1), status=409)
    req(preferences, linked, method="PUT", body=opt_in, headers={"Origin": "https://other.invalid"}, status=403)
    assert req(preferences, linked, method="PUT", body=opt_in)["subscribed"]
    assert req(preferences, linked, method="PUT", body=opt_in)["subscribed"]
    assert sql("SELECT count(*) FROM account_events WHERE action='telegram_expiry_subscription'") == "1"
    click(active, "到期提醒", "已订阅")
    tg.ask("退订", "已退订")
    assert not req(preferences, linked)["subscribed"]
    prefs = click(active, "到期提醒", "未订阅")
    click(prefs, "订阅提醒", "已订阅到期提醒")
    assert state()["subscribed"] == 1 and req(preferences, linked)["subscribed"]
    sql("UPDATE users SET membership_expires_at=now()+interval '1 day' WHERE username='reader'")
    # A policy revision wakes the long poller and triggers an immediate due check.
    change(menu)
    reminder = tg.response_card("会员温馨提示")
    assert reminder["chat_id"] == chat and "reader" in reminder["text"]
    assert sql("SELECT count(*) FROM telegram_registrations WHERE reminded_for IS NOT NULL") == "1"
    change(menu)
    tg.ask("/start", "你好，reader")
    # The old reminder is fenced after settings change. Free-text opt-out stays available.
    click(reminder, "退订", "已失效")
    tg.ask("退订", "已退订")
    assert state()["subscribed"] == 0 and not req(preferences, linked)["subscribed"]
    sql("UPDATE users SET membership_expires_at=now()+interval '2 hours' WHERE username='reader'")
    change(menu)
    active = tg.ask("/start", "你好，reader")
    sql("UPDATE users SET membership_expires_at=now()-interval '1 day' WHERE username='reader'")
    grace = tg.ask("/start", "会员已到期")
    assert "积分续期" in buttons(grace)
    assert all(name not in buttons(grace) for name in ("听书周报", "随机听一本", "每日签到", "听书任务"))
    click(active, "每日签到", "暂不可用")
    sql("UPDATE users SET membership_expires_at=now()+interval '2 days' WHERE username='reader'")
    sql("UPDATE site_rules SET points_enabled=false")
    click(active, "积分续期", "暂不可用")
    sql("UPDATE site_rules SET maintenance=true")
    paused = click(active, "听书周报", "维护中")
    assert "听书周报" not in buttons(paused)
    sql("UPDATE site_rules SET maintenance=false")
    restored = change(defaults)
    assert req("/api/v1/site")["telegram_registration"]
    assert restored["menu"] == defaults and restored["subscribed"] == 0
    click(active, "听书周报", "已失效")
    assert tg.calls.count("getMe") == dry_runs
    assert "读者社群" not in sql("SELECT details FROM account_events WHERE action LIKE 'telegram_%'")
    print("✓ Expiry reminder consent, deduplication, opt-out, maintenance and grace-period feature gates.", flush=True)
