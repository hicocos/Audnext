"""Membership admission and account suspension against a private PostgreSQL and a local Bot API."""
import secrets
import tempfile
import time
from pathlib import Path

from backend_support import BIN, cluster, run, wait_for
from catalog import seed
from telegram import (
    BASE,
    BOT,
    CHAT,
    DRAFT,
    JOIN,
    LOGIN,
    ME,
    SECRET,
    SITE,
    USERS,
    button,
    fake_telegram,
    fixture_exe,
    keyboard,
    service,
)

CHANNEL = -1_001_234_567_890
GROUP = -1_009_876_543_210
PUBLIC = "https://t.me/test_news"
PRIVATE = "https://t.me/+abcdefgh_1234567"
RULES = BASE + "/community"


class Rooms:
    links = frozenset({PUBLIC, PRIVATE})

    def __init__(self):
        self.state = {}
        self.outage = set()
        self.admin = {CHANNEL, GROUP}
        self.checks = []

    def member(self, room, user, status):
        result = {"user": {"id": user, "is_bot": user == BOT}, "status": status}
        if status in ("muted", "absent"):
            result.update(status="restricted", is_member=status == "muted")
        return result

    def respond(self, method, body):
        room = body["chat_id"]
        if method == "getChat":
            if room in ("@test_news", CHANNEL):
                value = {"id": CHANNEL, "type": "channel", "title": "新书频道", "username": "test_news"}
            elif room == GROUP:
                value = {"id": GROUP, "type": "supergroup", "title": "书友聊天群"}
            else:
                return 400, {"ok": False, "description": "chat not found"}
        else:
            assert room in (CHANNEL, GROUP)
            user = body["user_id"]
            self.checks.append((room, user))
            if room in self.outage:
                return 500, {"ok": False, "description": "private note"}
            status = ("administrator" if room in self.admin else "member") if user == BOT else self.state.get((room, user), "left")
            value = self.member(room, user, status)
        return 200, {"ok": True, "result": value}

    def event(self, tg, room, user, status, *, old=None, sent=None, commit=True, actor=None):
        previous = old or self.state.get((room, user), "left")
        if commit:
            self.state[(room, user)] = status
        return tg.add(chat_member={
            "chat": {"id": room, "type": "channel" if room == CHANNEL else "supergroup"},
            "date": sent or int(time.time()),
            "from": {"id": actor or user, "is_bot": False},
            "old_chat_member": self.member(room, user, previous),
            "new_chat_member": self.member(room, user, status),
        })


def check(client, sql, tg, password):
    rooms = tg.community = Rooms()
    req = client.request
    operator = client.login("trial", password)
    reader = client.login("reader", password)
    login = {"username": "reader", "password": password, "transport": "bearer", "device_name": "test"}
    news = {"target": "@test_news", "enabled": True, "url": "", "label": "加入新书频道"}
    group = {"target": str(GROUP), "enabled": True, "url": PRIVATE, "label": "加入书友群"}
    rules = {"prompt": "先加入书友会", "channel": news, "group": group, "notify": True,
             "delete_after_days": 7, "confirm_freeze": True, "confirm_delete": True}

    def state():
        return req(BASE, operator)

    def saved(data, status=200, *, check=False, who=operator, **kwargs):
        payload = {"revision": state()["revision"], **data}
        if check:
            return req(RULES + "/check", who, body=payload, status=status, **kwargs)
        return req(RULES, who, method="PUT", body=payload, status=status, **kwargs)

    def enable(on, status=200, **extra):
        return req(BASE, operator, method="PUT", status=status,
                   body={"revision": state()["revision"], "enabled": on, "confirm_freeze": True, **extra})

    def binding(peer=CHAT, fields="community_missing"):
        return sql(f"SELECT {fields} FROM telegram_registrations WHERE chat_id={peer}")

    def missing(mask, peer=CHAT):
        wait_for(lambda: binding(peer), str(mask))

    def due(peer=CHAT):
        sql(f"UPDATE telegram_registrations SET community_next_at=now() WHERE chat_id={peer}")

    assert state()["community"]["channel"] is None and state()["community"]["delete_after_days"] is None
    saved(rules, 422)
    enable(False, token=SECRET)
    first = state()["revision"]
    saved(rules, 403, who=reader)
    saved(rules, 403, check=True, headers={"Origin": "https://invalid.test"})
    saved(dict(rules, revision=first-1), 409)
    for bad in (
        {"delete_after_days": 0}, {"delete_after_days": 91}, {"prompt": "  "},
        {"channel": dict(news, target=PRIVATE)}, {"channel": dict(news, target="https://t.me/not/test_news")},
        {"channel": dict(news, url="https://t.me/other")}, {"group": dict(group, target=str(CHANNEL))},
        {"group": dict(group, url="https://other.example/+abcdefghi")}, {"group": dict(group, url="")},
        {"channel": dict(news, label="X"*19)}, {"group": None, "channel": None},
    ):
        saved({**rules, **bad}, 422)
    rooms.admin.remove(GROUP)
    assert saved(rules, 422, check=True)["code"] == "TELEGRAM_COMMUNITY_TARGET"
    rooms.admin.add(GROUP)
    checked = saved(dict(rules, channel=dict(news, target=PUBLIC+"/")), check=True)["community"]
    assert checked["channel"]["chat_id"] == CHANNEL and checked["channel"]["url"] == PUBLIC
    assert checked["group"]["title"] == "书友聊天群"
    assert state()["revision"] == first and not tg.member_updates and not tg.menu
    saved(dict(rules, confirm_freeze=False), 409)
    saved(dict(rules, confirm_delete=False), 409)
    assert saved(rules)["community"] == checked
    rooms.admin.remove(CHANNEL)
    enable(True, 422)
    assert not state()["enabled"] and "telegram_bot" not in req(SITE)
    rooms.admin.add(CHANNEL)
    enable(True)
    wait_for(lambda: tg.member_updates, True)
    assert PRIVATE not in str(req(SITE))
    print("✓ Separate targets, pinned IDs, validation, admin checks, explicit confirmations and safe activation.", flush=True)

    denied = tg.ask("/bind", "先加入书友会")
    assert button(denied, "加入新书频道", "url") == PUBLIC
    assert button(denied, "加入书友群", "url") == PRIVATE
    assert not binding() and "绑定码" not in denied["text"]
    again = button(denied, "重新检查")
    rooms.state[(CHANNEL, CHAT)] = "member"
    some = tg.press(again, "待加入")
    assert "已加入" in some["text"] and len(keyboard(some)) == 2
    rooms.state[(GROUP, CHAT)] = "muted"
    allowed = tg.press(button(some, "重新检查"), "绑定码")
    proof = {"code": button(allowed, "复制绑定码", "copy_text")["text"]}
    rooms.state[(CHANNEL, CHAT)] = "left"
    assert req(LOGIN, body=dict(login, telegram=proof), status=403)["code"] == "TELEGRAM_COMMUNITY_REQUIRED"
    rooms.outage.add(CHANNEL)
    assert req(LOGIN, body=dict(login, telegram=proof), status=503)["code"] == "TELEGRAM_COMMUNITY_UNAVAILABLE"
    rooms.outage.clear()
    rooms.state[(CHANNEL, CHAT)] = "creator"
    session = req(LOGIN, body=dict(login, telegram=proof))
    tg.response_card("绑定成功")
    assert binding(fields="community_verified_at IS NOT NULL") == "t"
    access = session["access_token"]
    req(ME, access)
    abs_token = client.login("reader", password, abs_client=True)
    member = tg.ask("/start", "已绑定")
    account = button(member, "我的账号")
    print("✓ Both targets required, restricted member admitted, web recheck before binding without invitation.", flush=True)

    # Other chats, stale transitions and mismatched subjects must not revoke access.
    rooms.event(tg, -33, CHAT, "left", old="member")
    rooms.event(tg, GROUP, CHAT, "left", old="member", sent=int(time.time())-3600, commit=False)
    rooms.event(tg, CHANNEL, CHAT+50, "left", old="member", actor=CHAT)
    wait_for(lambda: tg.ack, tg.sequence+1)
    assert tg.replies.empty() and binding() == "0"
    rooms.outage.add(CHANNEL)
    tg.press(account, "暂时无法确认")
    assert state()["community_stats"]["failed"] == 1
    req(ME, access)
    rooms.outage.clear()
    rooms.admin.remove(GROUP)
    tg.ask("/start", "暂时无法确认")
    req(ME, access)
    rooms.admin.add(GROUP)
    tg.ask("/start", "已绑定")
    assert state()["community_stats"]["failed"] == 0
    sql("""INSERT INTO playback_sessions(session_id,branch_id,user_id,device_id,
             item_id,version_id,initial_base_revision,start_position,active_until,sync_deadline_at,closed)
           SELECT gen_random_uuid(),gen_random_uuid(),u.user_id,d.device_id,i.item_id,i.version_id,
             0,'{}',now()+interval '15 minutes',now()+interval '1 day',false
           FROM users u JOIN devices d USING(user_id) CROSS JOIN catalog_items i
           WHERE u.username='reader' AND d.plugin_id IS NULL LIMIT 1;
           INSERT INTO download_leases(user_id,device_id,version_id,expires_at,media_channel)
           SELECT user_id,device_id,version_id,now()+interval '5 minutes','web' FROM playback_sessions;""")
    rooms.event(tg, GROUP, CHAT, "absent", actor=CHAT+8)
    alert = tg.response_card("网站账号已冻结")
    assert alert["chat_id"] == CHAT and "删除账号" in alert["text"] and "北京时间" in alert["text"]
    assert "reader" not in alert["text"] and len(keyboard(alert)) == 2
    missing(2)
    assert state()["community_stats"]["deleting"] == 1
    deadline = binding(fields="community_delete_at")
    assert binding(fields="community_delete_at-community_frozen_at=interval '168 hours'") == "t"
    assert sql("SELECT count(*)=1 AND bool_and(closed) FROM playback_sessions") == "t"
    assert sql("SELECT count(*) FROM download_leases") == "0"
    req(ME, access, status=401)
    req("/abs/api/me", abs_token, status=401)
    req("/abs/login", body={"username": "reader", "password": password}, status=403)
    req("/api/v1/auth/refresh", body={"refresh_token": session["refresh_token"]}, status=401)
    assert req(LOGIN, body=login, status=403)["code"] == "TELEGRAM_COMMUNITY_REQUIRED"
    blocked = req(USERS+"?status=telegramCommunity", operator)
    assert len(blocked) == 1 and blocked[0]["telegram_missing"] == 2 and blocked[0]["telegram_delete_at"]
    assert blocked[0]["telegram_binding"] and blocked[0]["telegram_frozen"]
    assert not req(USERS+"?status=telegramBlocked", operator)
    rooms.event(tg, GROUP, CHAT, "kicked", old="member")
    wait_for(lambda: tg.ack, tg.sequence+1)
    assert binding(fields="community_delete_at") == deadline and tg.replies.empty()
    tg.press(account, "网站账号已冻结")
    rooms.state[(CHANNEL, CHAT)] = "left"
    rooms.event(tg, GROUP, CHAT, "member")
    missing(1)
    assert binding(fields="community_delete_at") != deadline
    rooms.state[(CHANNEL, CHAT)] = "administrator"
    tg.press(button(alert, "重新检查"), "账号已解冻")
    missing(0)
    assert binding(fields="community_delete_at IS NULL") == "t"
    req(ME, access, status=401)
    req(ME, client.login("reader", password))
    print("✓ Live departure revokes sessions, playback and downloads. No duplicate timers or early unfreezes.", flush=True)

    visitor = CHAT + 1
    guest = tg.ask("/start register", "先加入书友会", visitor)
    rooms.state[(CHANNEL, visitor)] = "member"
    rooms.state[(GROUP, visitor)] = "member"
    tg.press(button(guest, "重新检查"), "用户名", visitor)
    registered = tg.ask("newreader", "设置密码", visitor)
    ticket = {"ticket": button(registered, "在浏览器继续", "url").split("#tg-register=")[1]}
    assert req(DRAFT, body=ticket)["username"] == "newreader"
    signup = {"username": "newreader", "password": password, "telegram": ticket}
    rooms.state[(GROUP, visitor)] = "kicked"
    assert req(DRAFT, body=ticket, status=403)["code"] == "TELEGRAM_COMMUNITY_REQUIRED"
    req(JOIN, body=signup, status=403)
    assert sql("SELECT count(*) FROM users WHERE username='newreader'") == "0"
    rooms.state[(GROUP, visitor)] = "member"
    req(JOIN, body=signup, status=201)
    tg.response_card("注册并绑定成功")
    assert binding(visitor, "community_verified_at IS NOT NULL") == "t"
    print("✓ Draft and registration both reject a ticket held across a departure. Rejoining permits one completion.", flush=True)

    # A confirmed missing target at the next review covers a lost update.
    # Disable notices, verify old callbacks cannot mutate state, then lose admin rights.
    quiet = dict(rules, notify=False)
    saved(quiet)
    rooms.state[(CHANNEL, CHAT)] = "left"
    due()
    missing(1)
    tg.press(account, "网站账号已冻结")
    assert tg.replies.empty()
    original = binding(fields="community_delete_at")
    saved(dict(quiet, prompt="确认加入后继续"))
    assert binding(fields="community_delete_at") == original
    saved(dict(quiet, delete_after_days=1))
    assert binding(fields="community_delete_at BETWEEN now()+interval '23 hours' AND now()+interval '25 hours'") == "t"
    saved(dict(quiet, delete_after_days=None))
    assert binding(fields="community_delete_at IS NULL AND community_frozen_at IS NOT NULL") == "t"
    saved(quiet)
    assert binding(fields="community_delete_at>now()+interval '167 hours'") == "t"

    def expired(peer):
        # Move only this temporary fixture's clock markers. Probe the actual deletion code.
        sql(f"""UPDATE telegram_registrations SET registered_at=now()-interval '13 days',
            community_verified_at=now()-interval '12 days',
            community_checked_at=now()-interval '2 days',community_frozen_at=now()-interval '10 days',
            community_delete_at=now()-interval '3 days',community_failed_at=NULL,community_next_at=now()
            WHERE chat_id={peer}""")

    rooms.admin.remove(CHANNEL)
    expired(CHAT)
    wait_for(lambda: binding(fields="community_failed_at IS NOT NULL"), "t")
    assert binding() == "1"
    assert sql("SELECT erased_at IS NULL FROM users WHERE username='reader'") == "t"
    rooms.admin.add(CHANNEL)
    rooms.outage.add(GROUP)
    expired(CHAT)
    wait_for(lambda: binding(fields="community_failed_at IS NOT NULL"), "t")
    assert binding() == "1"
    # The last check after a deadline must restore a user who has returned.
    rooms.state[(CHANNEL, CHAT)] = "member"
    rooms.outage.clear()
    due()
    missing(0)
    assert client.login("reader", password)
    rooms.event(tg, CHANNEL, CHAT, "left")
    missing(1)
    old_due = binding(fields="community_delete_at")
    with tg.cv:
        rooms.event(tg, CHANNEL, CHAT, "member")
        rooms.event(tg, CHANNEL, CHAT, "left")
    wait_for(lambda: tg.ack, tg.sequence+1)
    assert binding(fields="community_delete_at") not in ("", old_due)
    rooms.event(tg, CHANNEL, CHAT, "member")
    missing(0)
    assert tg.replies.empty()
    print("✓ Lost updates, adjustable grace, cancellation, failed checks and last-minute return cannot cause erasure.", flush=True)

    # Never mistake a disabled account, unverified legacy binding, or obsolete revision for a departure.
    rooms.event(tg, GROUP, visitor, "left")
    missing(2, visitor)
    account_state = USERS + "/" + binding(visitor, "user_id") + "/state"
    req(account_state, operator, method="PUT", body={"disabled": True}, status=204)
    assert binding(visitor, "community_delete_at IS NULL AND community_verified_at IS NULL") == "t"
    expired(visitor)
    sql(f"""UPDATE telegram_registrations SET community_checked_at=clock_timestamp()
            WHERE chat_id={visitor}""")
    direct = f"""SELECT erase_departed_telegram_reader(flow_id,(SELECT revision FROM telegram_settings),
                  community_delete_at) FROM telegram_registrations WHERE chat_id={visitor}"""
    assert sql(direct, "-U", "ab_api") == "f"
    rooms.event(tg, GROUP, visitor, "member")
    wait_for(lambda: tg.ack, tg.sequence+1)
    assert sql("SELECT disabled_at IS NOT NULL AND erased_at IS NULL FROM users WHERE username='newreader'") == "t"
    req(account_state, operator, method="PUT", body={"disabled": False}, status=204)
    assert binding(visitor, "community_delete_at IS NULL") == "t"
    due(visitor)
    missing(0, visitor)
    rooms.event(tg, GROUP, visitor, "kicked")
    missing(2, visitor)
    identifier = binding(visitor, "user_id")
    assert binding(visitor, "community_delete_at IS NOT NULL") == "t"
    # A recent binding cannot be removed with older timestamps, even when
    # the other columns claim an overdue and successful final check.
    sql(f"""UPDATE telegram_registrations SET registered_at=now(),community_verified_at=now()-interval '10 days',
        community_frozen_at=now()-interval '9 days',community_delete_at=now()-interval '2 days',
        community_checked_at=now(), community_next_at=now()+interval '1 hour' WHERE chat_id={visitor}""")
    assert sql(direct, "-U", "ab_api") == "f"
    sql(f"UPDATE telegram_registrations SET registered_at=now()-interval '14 days' WHERE chat_id={visitor}")
    assert sql(direct.replace("SELECT revision", "SELECT revision-1"), "-U", "ab_api") == "f"
    expired(visitor)
    missing("", visitor)
    assert sql(f"""SELECT erased_at IS NOT NULL AND disabled_at IS NOT NULL AND username LIKE 'erased:%'
                   AND password_hash='$argon2id$erased' FROM users WHERE user_id='{identifier}'""") == "t"
    assert sql(f"SELECT count(*) FROM devices WHERE user_id='{identifier}'") == "0"
    assert sql(f"SELECT count(*) FROM account_events WHERE action='telegram_departure_erased' AND subject='{identifier}'") == "1"
    assert state()["community_stats"]["deleting"] == 0 and req(ME, operator)["username"] == "trial"
    print("✓ Manual suspensions preserved, revision fenced. Confirmed absence after the deadline removes the original binding and personal data once.", flush=True)

    # Existing bindings predating a target only freeze. Turning either switch
    # off can be done even if Telegram is no longer reachable.
    channel_only = dict(quiet, group=None)
    rooms.state[(GROUP, CHAT)] = "left"
    saved(channel_only)
    wait_for(lambda: binding(fields="community_verified_at IS NOT NULL"), "t")
    tg.ask("/start", "已绑定")
    saved(quiet)
    missing(2)
    assert binding(fields="community_verified_at IS NULL AND community_delete_at IS NULL") == "t"
    rooms.outage.update((CHANNEL, GROUP))
    muted = dict(quiet, delete_after_days=None,
                 channel=dict(news, enabled=False, target=str(CHANNEL), url=PUBLIC), group=dict(group, enabled=False))
    saved(muted)
    missing(0)
    wait_for(lambda: tg.member_updates, False)
    assert client.login("reader", password)
    rooms.outage.clear()
    saved(dict(quiet, channel=None))
    missing(2)
    rooms.outage.update((CHANNEL, GROUP))
    enable(False)
    missing(0)
    assert client.login("reader", password)
    assert binding(fields="community_delete_at IS NULL AND community_next_at IS NULL") == "t"
    audit = sql("SELECT details FROM account_events WHERE action LIKE 'telegram_%'")
    assert all(secret not in audit for secret in (PRIVATE, SECRET, str(CHANNEL), str(GROUP), str(CHAT)))
    print("✓ Independent switches, offline recovery, redacted audit. No deletion timers on first enforcement.", flush=True)


def main():
    binary = fixture_exe()
    with tempfile.TemporaryDirectory(prefix="audnext-community-") as folder:
        work = Path(folder)
        with cluster(work) as (env, sql), fake_telegram() as (tg, port):
            for sub in ("covers", "tracks"):
                (work/"media"/sub).mkdir(parents=True)
            key = work/"install-key"
            key.write_text(secrets.token_urlsafe(32))
            key.chmod(0o600)
            env.update(AB_INVITE_KEY_FILE=str(key))
            password = secrets.token_urlsafe(24)
            for name, extra in [("trial", ["--operator"]), ("reader", [])]:
                run(BIN/"audiobook-api", "bootstrap-user", name, *extra, env=env, input=password)
            seed(sql, 20, 2)
            sql("UPDATE site_rules SET registration='open'")
            with service(work, env, port, binary) as client:
                check(client, sql, tg, password)
            assert PRIVATE not in (work/"api.log").read_text()


if __name__ == "__main__":
    main()
