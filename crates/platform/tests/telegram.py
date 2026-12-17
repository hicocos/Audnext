"""Telegram registration, one-to-one binding and session gates. Local Bot API fixture, disposable DB, no external calls."""
import argparse
import contextlib
import hmac
import http.server
import json
import queue
import re
import secrets
import socketserver
import ssl
import subprocess
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from email import policy
from email.parser import BytesParser
from pathlib import Path
from urllib.parse import urlencode

from backend_support import (
    BIN,
    PG,
    REPO,
    Client,
    cluster,
    free_port,
    grant_roles,
    process,
    run,
    wait_for,
)
from catalog import seed
from telegram_menu import check_menu

BOT = 5_000_000_001
CHAT = 4_500_000_000
SECRET = f"{BOT}:" + secrets.token_urlsafe(27)
BASE = "/api/v1/admin/telegram"


class Telegram:
    def __init__(self):
        self.updates = []
        self.calls = []
        self.ack = 0
        self.sequence = 100
        self.cv = threading.Condition()
        self.replies = queue.Queue()
        self.fail = {}
        self.webhook = ""
        self.errors = []
        self.menu = None
        self.community = None
        self.member_updates = False

    def response(self, path, body):
        root, method = path.rsplit("/", 1)
        assert root == f"/bot{SECRET}", "Unexpected credential"
        with self.cv:
            self.calls.append(method)
            if method in self.fail:
                code, message = self.fail.pop(method)
                return code, {"ok": False, "error_code": code, "description": message,
                              "parameters": {"retry_after": 1}}
            if method == "getMe":
                result = {"id": BOT, "is_bot": True, "username": "fixture_bot"}
            elif method == "getWebhookInfo":
                result = {"url": self.webhook, "pending_update_count": len(self.updates)}
            elif method == "getUpdates":
                assert body["timeout"] > 0 and 0 < body["limit"] <= 100
                self.member_updates = "chat_member" in body["allowed_updates"]
                assert not self.member_updates or self.community is not None
                assert set(body["allowed_updates"]) == {"message", "callback_query"} | ({"chat_member"} if self.member_updates else set())
                self.ack = max(self.ack, body.get("offset", 0))
                self.updates[:] = [row for row in self.updates if row["update_id"] >= self.ack]
                if not self.updates:
                    self.cv.wait(.25)
                result = self.updates[:body["limit"]]
            elif method in ("getChat", "getChatMember") and self.community:
                return self.community.respond(method, body)
            elif method == "setMyCommands":
                assert body["scope"]["type"] == "chat" and body["scope"]["chat_id"] >= CHAT
                assert len({row["command"] for row in body["commands"]}) == len(body["commands"])
                self.menu = body["commands"]
                result = True
            elif method == "answerCallbackQuery":
                assert body["callback_query_id"]
                result = True
            elif method in ("sendMessage", "editMessageText"):
                assert body["chat_id"] >= CHAT and "parse_mode" not in body
                assert body["link_preview_options"]["is_disabled"]
                text = body["text"]
                assert 0 < len(text.encode("utf-16-le")) <= 8192
                assert SECRET not in text and "private note" not in text
                if method == "sendMessage":
                    assert body["protect_content"]
                else:
                    assert body["message_id"] == 78
                for row in keyboard(body):
                    for item in row:
                        assert item["text"]
                        if "callback_data" in item:
                            assert 0 < len(item["callback_data"].encode()) <= 64
                        else:
                            if "copy_text" in item:
                                assert len(item["copy_text"]["text"]) == 12
                                continue
                            item = item.get("web_app", item)
                            url = item["url"]
                            assert (url.startswith("https://localhost/app/") or url == "https://example.org/community"
                                    or self.community and url in self.community.links)
                            assert "?" not in url.split("#")[0]
                            assert item.get("style") in (None, "primary", "success", "danger")
                self.replies.put(body)
                result = {"message_id": 78}
            else:
                raise AssertionError(method)
            return 200, {"ok": True, "result": result}

    def add(self, **fields):
        with self.cv:
            self.sequence += 1
            self.updates.append({"update_id": self.sequence, **fields})
            self.cv.notify_all()
        return self.sequence

    def message(self, text, *, sender=CHAT, chat=None, kind="private", sent=None, **extra):
        return self.add(message={"from": {"id": sender, "is_bot": False},
            "chat": {"type": kind, "id": chat or sender}, "date": sent or int(time.time()),
            "text": text, "message_id": 23, **extra})

    def tap(self, data, *, sender=CHAT, chat=None, bot=BOT):
        return self.add(callback_query={"id": str(self.sequence), "from": {"id": sender, "is_bot": False},
            "message": {"date": int(time.time()), "message_id": 78, "from": {"id": bot, "is_bot": True},
                        "chat": {"id": chat or sender, "type": "private"}}, "data": data})

    def response_card(self, expected):
        try:
            card = self.replies.get(timeout=6)
        except queue.Empty:
            raise AssertionError(("missing reply", expected, self.errors, self.calls[-12:])) from None
        assert expected in card["text"], (expected, card["text"])
        return card

    def ask(self, text, expected, sender=CHAT):
        self.message(text, sender=sender)
        return self.response_card(expected)

    def press(self, data, expected, sender=CHAT):
        self.tap(data, sender=sender)
        return self.response_card(expected)


def keyboard(card):
    return card.get("reply_markup", {}).get("inline_keyboard", [])


def button(card, part, key="callback_data"):
    for row in keyboard(card):
        for item in row:
            if part in item["text"]:
                return item[key]
    raise AssertionError((part, [item["text"] for row in keyboard(card) for item in row]))


@contextlib.contextmanager
def fake_telegram():
    tg = Telegram()

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            try:
                payload = self.rfile.read(int(self.headers["Content-Length"]))
                assert self.headers.get_content_type() == "application/json"
                data = json.loads(payload)
                code, body = tg.response(self.path, data)
            except (AssertionError, AttributeError, IndexError, KeyError, TypeError, ValueError, OSError) as exc:
                tg.errors.append(str(exc).replace(SECRET, "redacted"))
                code, body = 500, {"ok": False}
            self.send_response(code)
            if code == 302:
                self.send_header("Location", "/must-not-follow")
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            with contextlib.suppress(OSError):
                self.wfile.write(json.dumps(body).encode())

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield tg, server.server_port
        finally:
            server.shutdown()
            thread.join()
        assert not tg.errors, tg.errors


def fixture_exe():
    args = ["cargo", "test", "--lib", "--locked", "--no-run", "--message-format=json"]
    if BIN.name == "release":
        args.append("--release")
    events = [json.loads(line) for line in run(*args, cwd=REPO).splitlines()]
    return next(evt["executable"] for evt in events if evt.get("executable") and
                evt["target"]["name"] == "audiobook_platform")


@contextlib.contextmanager
def service(work, env, port, exe, name="api"):
    local = free_port()
    options = dict(env, AB_API_LISTEN=f"127.0.0.1:{local}",
                   AB_MEDIA_DIR=str(work/"media"), AUDNEXT_TEST_TELEGRAM_PORT=str(port))
    log = work / f"{name}.log"
    client = Client(local)
    with process(exe, options, log, "--ignored", "--exact", "http::telegram::tests::fixture",
                 "--nocapture") as proc:
        for _ in range(100):
            assert proc.poll() is None
            try:
                client.request("/readyz")
                break
            except ConnectionRefusedError:
                client.http.close()
                time.sleep(.06)
        else:
            raise TimeoutError("fixture")
        try:
            yield client
        finally:
            client.http.close()
    assert SECRET not in log.read_text() and "private note" not in log.read_text()


def app_data(user, at=None):
    fields = {"auth_date": str(at or int(time.time())),
              "query_id": "fixture-id", "user": json.dumps({"id": user, "first_name": "Reader"})}
    secret = hmac.digest(b"WebAppData", SECRET.encode(), "sha256")
    data = "\n".join(f"{k}={fields[k]}" for k in sorted(fields))
    fields["hash"] = hmac.digest(secret, data.encode(), "sha256").hex()
    return urlencode(fields)


LOGIN = "/api/v1/auth/login"
JOIN = "/api/v1/auth/join"
DRAFT = "/api/v1/auth/telegram"
ME = "/api/v1/me"
SITE = "/api/v1/site"
USERS = "/api/v1/admin/users"
INVITES = "/api/v1/admin/invites"


@contextlib.contextmanager
def mailbox(work, env):
    """A private TLS-only inbox for the real registration email path."""
    root, crt, key = work/"root.pem", work/"mail.pem", work/"mail.key"
    ext = work/"mail.ext"
    ext.write_text("basicConstraints=CA:FALSE\nsubjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n")
    run("openssl", "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
        "-subj", "/CN=TestCA", "-keyout", work/"root.key", "-out", root, stderr=subprocess.DEVNULL)
    run("openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
        "-keyout", key, "-out", work/"mail.csr", stderr=subprocess.DEVNULL)
    run("openssl", "x509", "-req", "-in", work/"mail.csr", "-CA", root, "-CAkey", work/"root.key",
        "-CAcreateserial", "-out", crt, "-days", "1", "-extfile", ext, stderr=subprocess.DEVNULL)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(crt, key)
    env["SSL_CERT_FILE"] = str(root)
    codes = queue.Queue()

    class Inbox(socketserver.StreamRequestHandler):
        def handle(self):
            self.connection.settimeout(6)
            self.wfile.write(b"220 localhost ESMTP\r\n")
            for line in self.rfile:
                if line.startswith(b"QUIT"):
                    self.wfile.write(b"221 bye\r\n")
                    return
                if line.startswith(b"DATA"):
                    self.wfile.write(b"354 send\r\n")
                    data = bytearray()
                    for chunk in self.rfile:
                        if chunk == b".\r\n":
                            break
                        data.extend(chunk)
                    message = BytesParser(policy=policy.default).parsebytes(data)
                    text = message.get_body(preferencelist=("plain",)).get_content()
                    value = re.search(r"验证码是 (\d{6})", text).group(1)
                    assert value in message.get_body(preferencelist=("html",)).get_content()
                    codes.put(value)
                self.wfile.write(b"250 OK\r\n")

    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Inbox) as server:
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1], codes
        finally:
            server.shutdown()
            thread.join()


def during_reader_write(env, sql, activate):
    # Reproduce an in-flight reader request that has already passed the
    # credential check and will commit media leases just before enforcement.
    with subprocess.Popen([PG/"psql", "-XqAt", "-v", "ON_ERROR_STOP=1"], env=env,
                          text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        proc.stdin.write("""BEGIN;
            SELECT pg_backend_pid() FROM users WHERE username='reader' FOR NO KEY UPDATE;
        """)
        proc.stdin.flush()
        blocker = int(proc.stdout.readline())
        with ThreadPoolExecutor(max_workers=1) as workers:
            enabled = workers.submit(activate)
            try:
                wait_for(lambda: sql(f"SELECT EXISTS(SELECT FROM pg_stat_activity WHERE {blocker}=ANY(pg_blocking_pids(pid)))"), "t", timeout=3)
                proc.stdin.write("""INSERT INTO playback_sessions(session_id,branch_id,user_id,device_id,
                        item_id,version_id,initial_base_revision,start_position,active_until,sync_deadline_at,closed)
                      SELECT gen_random_uuid(),gen_random_uuid(),u.user_id,d.device_id,i.item_id,i.version_id,
                          0,'{}',now()+interval '15 minutes',now()+interval '1 day',false
                      FROM users u JOIN devices d USING(user_id) CROSS JOIN catalog_items i
                      WHERE u.username='reader' AND d.plugin_id IS NULL LIMIT 1;
                    INSERT INTO download_leases(user_id,device_id,version_id,expires_at,media_channel)
                      SELECT user_id,device_id,version_id,now()+interval '5 minutes','web' FROM playback_sessions;
                    COMMIT;
                """)
            finally:
                proc.stdin.close()
            assert proc.wait(timeout=5) == 0
            result = enabled.result()
    assert sql("SELECT count(*)=1 AND bool_and(closed) FROM playback_sessions") == "t"
    assert sql("SELECT count(*) FROM download_leases") == "0"
    print("✓ Activation fences in-flight reader writes and closes committed playback and download leases.", flush=True)
    return result


def check(work, env, sql, exe, long=False):
    with fake_telegram() as (tg, port), mailbox(work, env) as mail:
        for folder in ("covers", "tracks"):
            (work / "media" / folder).mkdir(parents=True)
        key = work / "install-key"
        key.write_text(secrets.token_urlsafe(32))
        key.chmod(0o600)
        env.update(AB_INVITE_KEY_FILE=str(key))
        password = secrets.token_urlsafe(24)
        for name, extra in [("trial", ["--operator"]), ("reader", [])]:
            run(BIN/"audiobook-api", "bootstrap-user", name, *extra, env=env, input=password)
        seed(sql, 20, 2)
        sql("UPDATE site_rules SET registration='open'")
        for table in ("telegram_registrations", "telegram_settings", "telegram_renewals", "telegram_quizzes"):
            assert sql(f"SELECT has_table_privilege('ab_worker','{table}','SELECT')") == "f"
        assert sql("SELECT count(*) FROM builtin_plugins WHERE id='telegram-bot'") == "0"
        with service(work, env, port, exe) as client:
            req = client.request
            operator = client.login("trial", password)
            creds = {"username": "reader", "password": password, "transport": "bearer", "device_name": "test"}
            session = req(LOGIN, body=creds)
            reader = session["access_token"]
            req(JOIN, body={"username": "online", "password": password}, status=201)
            assert "telegram_bot" not in req(SITE)
            assert not tg.calls
            assert "telegram-bot" not in str(req("/api/v1/admin/plugins", operator))

            def settings():
                value = req(BASE, operator)
                assert SECRET not in str(value) and "token" not in value and str(CHAT) not in str(value)
                return value

            def change(payload, status=200, who=operator, **kwargs):
                return req(BASE, who, body=payload, method="PUT", status=status, **kwargs)

            def issue(count=3):
                batch = req(INVITES, operator, body={"quantity": count, "membership_days": 30}, status=201)
                return req(INVITES + "/batches/" + batch["batch_id"] + "/codes", operator, method="POST")["items"]

            def code(sender):
                card = tg.ask("/start bind", "绑定码", sender)
                assert card["chat_id"] == sender
                value = button(card, "复制绑定码", "copy_text")["text"]
                assert value not in button(card, "前往网站", "url")
                return value

            cfg = settings()
            rev = cfg["revision"]
            assert not cfg["enabled"] and not cfg["configured"] and cfg["unbound"] == 2
            payload = {"revision": rev, "enabled": False, "token": SECRET}
            req(BASE, status=401)
            req(BASE, reader, status=403)
            change(payload, 403, reader)
            change(payload, 403, headers={"Origin": "https://wrong.test"})
            change(dict(payload, extra=1), 422)
            change(dict(payload, token="invalid"), 422)
            change(dict(payload, enabled=True), 409)
            assert not tg.calls and not cfg["has_invites"]
            tg.webhook = "https://example.invalid/private"
            change(payload, 409)
            tg.webhook = ""
            tg.fail["getMe"] = (302, "redirect")
            change(payload, 502)
            assert not settings()["configured"]
            cfg = change(payload)
            assert cfg["configured"] and cfg["readable"] and not cfg["enabled"]
            assert "telegram_bot" not in req(SITE) and "getUpdates" not in tg.calls
            change(payload, 409)
            test = {"revision": cfg["revision"]}
            assert req(BASE + "/test", operator, body=test) == {"username": "fixture_bot"}
            req(BASE + "/test", operator, body=test, status=429)
            assert "sendMessage" not in tg.calls and "getUpdates" not in tg.calls
            assert sql("SELECT position('" + SECRET + "'::bytea IN token_ciphertext) FROM telegram_settings") == "0"
            print("✓ Default off, no plugin, role and origin guards, webhook, encrypted token and private dry run.", flush=True)

            sql("UPDATE site_rules SET registration='invite'")
            abs_access = client.login("reader", password, abs_client=True)
            req("/abs/api/me", abs_access)
            confirmation = dict(test, enabled=True, confirm_freeze=True, expected_unbound=2)
            assert change(dict(confirmation, expected_unbound=1), 409)["code"] == "TELEGRAM_CHANGED"
            assert not settings()["enabled"] and req(ME, reader)["username"] == "reader"
            cfg = during_reader_write(env, sql, lambda: change(confirmation))
            assert cfg["enabled"] and req(SITE)["telegram_bot"] == "fixture_bot"
            req(BASE, operator, method="DELETE", body={"revision": cfg["revision"]}, status=409)
            assert req(ME, operator)["username"] == "trial"
            req(ME, reader, status=401)
            req("/api/v1/auth/refresh", body={"refresh_token": session["refresh_token"]}, status=401)
            req("/abs/api/me", abs_access, status=401)
            req("/abs/login", body={"username": "reader", "password": password}, status=403)
            req(LOGIN, body=dict(creds, password="not-the-password"), status=401)
            assert req(LOGIN, body=creds, status=403)["code"] == "TELEGRAM_BINDING_REQUIRED"
            req(JOIN, body={"username": "future", "password": password}, status=403)
            blocked = req(USERS + "?status=telegramBlocked", operator)
            assert {row["username"] for row in blocked} == {"reader", "online"}
            assert all(row["telegram_frozen"] and not row["disabled_at"] for row in blocked)
            print("✓ Enforcement revokes reader sessions, refresh and ABS access while preserving administrator recovery.", flush=True)

            tg.message("private note", kind="group")
            tg.message("/bind", sender=CHAT+1, chat=CHAT)
            tg.message("/bind", forward_origin={"type":"user"})
            tg.message("/start", via_bot={"id":1})
            tg.message("/bind", sent=int(time.time())-300)
            tg.message("/start@someone_else")
            tg.message("/bind", business_connection_id="one")
            tg.tap("invalid", bot=BOT+1)
            wait_for(lambda: tg.ack, tg.sequence+1)
            assert tg.replies.empty()
            welcome = tg.ask("/start", "注册")
            assert len(keyboard(welcome)[0]) == 2
            wait_for(lambda: bool(tg.menu), True)
            assert [cmd["command"] for cmd in tg.menu] == ["start", "bind"]
            tg.press(button(welcome, "注册"), "失效", CHAT+1)
            tg.fail["editMessageText"] = (429, "retry")
            ask = tg.press(button(welcome, "注册"), "邀请码")
            tg.press(button(ask, "取消"), "已取消")
            tg.press(button(ask, "取消"), "失效")
            value = code(CHAT)
            replacement = code(CHAT)
            assert value != replacement
            proof = {"code": replacement}
            req(LOGIN, body=dict(creds, telegram={"code": value}), status=422)
            req(LOGIN, body=dict(creds, telegram=proof, password="bad"), status=401)
            req(LOGIN, body=dict(creds, telegram=proof, username="trial"), status=409)
            linked = req(LOGIN, body=dict(creds, telegram=proof))["access_token"]
            assert req(ME, linked)["username"] == "reader"
            tg.response_card("绑定成功")
            req(ME, reader, status=401)
            req(LOGIN, body=dict(creds, telegram=proof, username="online"), status=422)
            req(LOGIN, body=dict(creds, telegram=proof), status=409)
            assert client.login("reader", password, abs_client=True)
            assert "reader" in tg.ask("/bind", "已绑定")["text"]
            assert settings()["bound"] == 1
            print("✓ Private messages, two commands, signed buttons, flood retry and binding with the real website password.", flush=True)
            if long:
                check_menu(req, sql, tg, operator, linked, button, keyboard, CHAT)
            codes = issue(4)
            assert settings()["has_invites"]
            visitor = CHAT+2
            tg.ask("/start register", "邀请码", visitor)
            tg.ask("https://other.invalid/app/#invite="+codes[0]["code"], "请发送", visitor)
            tg.ask("ABCD2345EFGH", "无效", visitor)
            tg.ask("https://localhost/app/#invite="+codes[0]["code"], "已验证", visitor)
            tg.ask("中文账户名", "用户名", visitor)
            tg.ask("reader", "使用", visitor)
            done = tg.ask("novice", "设置密码", visitor)
            link = button(done, "在浏览器继续", "url")
            assert button(done, "设置密码", "web_app") == {"url": link}
            ticket = link.split("#tg-register=")[1]
            assert len(ticket) == 43
            assert sql("SELECT count(*) FROM users WHERE username='novice'") == "0"
            assert sql("SELECT sum(uses) FROM invitations") == "0"
            for bad in (app_data(visitor+1), app_data(visitor, 1), "garbled", app_data(visitor)+"&auth_date=1"):
                req(DRAFT, body={"ticket": ticket, "init_data": bad}, status=422)
            signup = {"ticket": ticket, "init_data": app_data(visitor)}
            draft = req(DRAFT, body=signup)
            assert draft["username"] == "novice" and draft["invited"]
            assert req(DRAFT, body={"ticket": ticket}) == draft
            req(DRAFT, body=signup, headers={"Origin":"https://wrong.test"}, status=403)
            data = {"username": "novice", "password": password, "telegram": signup}
            req(JOIN, body=dict(data, invite=codes[1]["code"]), status=422)
            req(JOIN, body=dict(data, username="another"), status=422)
            req(JOIN, body=dict(data, password="bad"), status=422)
            assert sql("SELECT sum(uses) FROM invitations") == "0"
            req(JOIN, body=data, status=201)
            tg.response_card("注册并绑定成功")
            req(JOIN, body=data, status=422)
            req(DRAFT, body=signup, status=422)
            assert client.login("novice", password)
            assert sql("SELECT sum(uses) FROM invitations") == "1"
            assert settings()["bound"] == 2
            assert sql("SELECT count(*) FROM telegram_registrations WHERE user_id IS NOT NULL AND num_nonnulls(code_hash,ticket_hash,username,invite_hash)>0") == "0"
            print("✓ Invitation and username via chat, signed Mini App identity, web fallback and single atomic registration.", flush=True)

            expired = code(CHAT+3)
            sql(f"UPDATE telegram_registrations SET expires_at=now()-interval '1 second' WHERE chat_id={CHAT+3}")
            req(LOGIN, body=dict(creds, username="online", telegram={"code": expired}), status=422)
            entry = code(CHAT+3)
            direct = {"username": "webuser", "password": password, "telegram": {"code": entry}}
            req(JOIN, body=direct, status=422)
            direct.update(invite=codes[1]["code"])
            req(JOIN, body=dict(direct, username="reader"), status=409)
            assert sql("SELECT sum(uses) FROM invitations") == "1"
            req(JOIN, body=direct, status=201)
            tg.response_card("注册并绑定成功")
            assert sql("SELECT sum(uses) FROM invitations") == "2"
            sql("UPDATE site_rules SET registration='closed'")
            closed = tg.ask("/start", "关闭注册", CHAT+4)
            assert len(keyboard(closed)[0]) == 1
            tg.ask("/register", "关闭注册", CHAT+4)
            sql("UPDATE site_rules SET registration='open'")
            tg.ask("/register", "用户名", CHAT+4)
            tg.fail["sendMessage"] = (400, "Bad Request: BUTTON_TYPE_INVALID")
            end = tg.ask("someone", "设置密码", CHAT+4)
            assert all("web_app" not in btn for row in keyboard(end) for btn in row)
            canceled = {"ticket": button(end, "在浏览器继续", "url").split("=")[1]}
            tg.press(button(end, "取消"), "已取消", CHAT+4)
            req(DRAFT, body=canceled, status=422)
            tg.ask("/register", "用户名", CHAT+4)
            end = tg.ask("someone", "设置密码", CHAT+4)
            pending = {"ticket": button(end, "在浏览器继续", "url").split("=")[1]}
            sql("UPDATE site_rules SET registration='closed'")
            req(JOIN, body={"username": "someone", "password": password, "telegram": pending}, status=403)
            sql("UPDATE site_rules SET registration='open'")
            assert not req(DRAFT, body=pending)["invited"]
            assert sql("SELECT count(*) FROM users WHERE username='someone'") == "0"
            print("✓ Web-first registration, duplicate name rollback, link cancellation, expiry and changed registration rules.", flush=True)

            port_mail, inbox = mail
            sql(f"""UPDATE smtp_settings SET enabled=true,host='127.0.0.1',port={port_mail},auth=false,
                registration_email_required=true,from_address='noreply@example.invalid'""")
            address = "mailqa@example.invalid"
            request_code = "/api/v1/auth/registration-code"
            req(request_code, body={"email": address}, status=403)
            req(request_code, body={"email": address, "telegram": pending}, status=204)
            digits = inbox.get(timeout=3)
            assert len(digits) == 6
            person = {"username": "someone", "password": password, "telegram": pending, "email": address}
            wrong = f"{(int(digits)+1)%1_000_000:06d}"
            req(JOIN, body=dict(person, email_code=wrong), status=422)
            assert sql("SELECT count(*) FROM users WHERE username='someone'") == "0"
            req(JOIN, body=dict(person, email_code=digits), status=201)
            tg.response_card("注册并绑定成功")
            assert sql("SELECT count(*) FROM registration_codes") == "0"
            assert sql("SELECT count(*) FROM reader_email e JOIN users u USING(user_id) WHERE u.username='someone' AND e.email='mailqa@example.invalid'") == "1"
            sql("UPDATE smtp_settings SET registration_email_required=false,enabled=false")
            sql("UPDATE users SET disabled_at=now() WHERE username='someone'")
            req(LOGIN, body=dict(creds, username="someone"), status=401)
            assert "someone" not in tg.ask("/start", "不可用", CHAT+4)["text"]
            sql("UPDATE users SET erased_at=now() WHERE username='someone'")
            assert sql(f"SELECT count(*) FROM telegram_registrations WHERE chat_id={CHAT+4}") == "0"

            # A configured invite challenge must stay on the website. No
            # provider requests are made here because proofs are omitted.
            sql("""UPDATE site_rules SET registration='invite';
                UPDATE geetest_settings SET enabled=true,policy=jsonb_set(jsonb_set(
                   policy,'{scenes,join}','"smart"'),'{scenes,invite}','"smart"')""")
            tg.ask("/register", "用户名", CHAT+8)
            finish = tg.ask("another", "设置密码", CHAT+8)
            ticket2 = {"ticket": button(finish, "在浏览器继续", "url").split("=")[1]}
            assert not req(DRAFT, body=ticket2)["invited"]
            data = {"username": "another", "password": password, "telegram": ticket2, "invite": codes[2]["code"]}
            assert req(JOIN, body=data, status=403)["code"] == "GEETEST_REQUIRED"
            assert sql("SELECT sum(uses) FROM invitations") == "2"
            sql("""UPDATE geetest_settings SET enabled=false;
                   UPDATE site_rules SET registration='open'""")
            print("✓ TLS registration email, invalid code rollback, CAPTCHA checks, account suspension and erasure.", flush=True)

            users = req(USERS, operator)
            assert str(CHAT) not in str(users)
            binding = next(u for u in users if u["username"] == "reader")["telegram_binding"]
            unlink = BASE + "/bindings/" + binding
            req(unlink, linked, method="DELETE", status=403)
            req(unlink, operator, method="DELETE", status=204)
            req(unlink, operator, method="DELETE", status=404)
            req(ME, linked, status=401)
            req(LOGIN, body=creds, status=403)
            assert settings()["bound"] == 2

            # One binding credential cannot be spent on two separate users.
            racing = code(CHAT+5)
            def race(username):
                other = Client(client.port)
                try:
                    payload = dict(creds, username=username, telegram={"code": racing})
                    with contextlib.closing(other.http) as connection:
                        connection.request("POST", LOGIN, json.dumps(payload),
                                           {"Content-Type":"application/json","Origin":"https://localhost"})
                        res = connection.getresponse()
                        res.read()
                        return res.status
                finally:
                    other.http.close()
            with ThreadPoolExecutor(max_workers=2) as workers:
                assert sorted(workers.map(race, ["reader", "online"])) == [200, 422]
            tg.response_card("绑定成功")
            assert settings()["bound"] == 3
            # Expiry is a separate policy. Binding can unlock the existing
            # grace-period renewal path, but never grants extra time or points.
            run(BIN/"audiobook-api", "bootstrap-user", "graceuser", env=env, input=password)
            sql("UPDATE users SET membership_expires_at=now()-interval '1 day' WHERE username='graceuser'")
            wallet = "/api/v1/auth/membership-points"
            expired_user = {"username": "graceuser", "password": password}
            assert req(wallet, body=expired_user, status=403)["code"] == "TELEGRAM_BINDING_REQUIRED"
            assert req("/api/v1/auth/renew-membership", body=dict(expired_user, days=30, max_points=300), status=403)["code"] == "TELEGRAM_BINDING_REQUIRED"
            before_expiry = sql("SELECT membership_expires_at,points_balance FROM users WHERE username='graceuser'")
            attempt = dict(creds, username="graceuser", telegram={"code": code(CHAT+9)})
            assert req(LOGIN, body=attempt, status=403)["code"] == "MEMBERSHIP_EXPIRED"
            tg.response_card("绑定成功")
            assert req(wallet, body=expired_user)["membership_status"] == "grace"
            assert sql("SELECT membership_expires_at,points_balance FROM users WHERE username='graceuser'") == before_expiry
            assert req(LOGIN, body=dict(creds, username="graceuser"), status=403)["code"] == "MEMBERSHIP_EXPIRED"
            print("✓ Grace renewal needs a binding and a correct password. Binding adds no points or time.", flush=True)
            if long:
                stress(client, sql, tg, password)

            # A lost Telegram key cannot block administrator recovery or
            # cause an implicit fallback to an entirely different key.
            still_active = client.login("novice", password)
            bad_env = dict(env, AB_TELEGRAM_KEY_FILE=str(work/"missing-telegram-key"))
            with service(work, bad_env, port, exe, name="emergency") as emergency:
                rescue = emergency.login("trial", password)
                state = emergency.request(BASE, rescue)
                assert not state["readable"] and not state["key_available"] and state["enabled"]
                result = emergency.request(BASE, rescue, method="PUT", body={"enabled": False,"revision": state["revision"]})
                assert not result["enabled"] and result["configured"]
            if long:
                sql("""WITH readers AS (
                        INSERT INTO users(username,password_hash)
                        SELECT 'batch-'||n,'$argon2id$test-only' FROM generate_series(1,4100) n
                        RETURNING user_id
                    ), issued AS (
                        INSERT INTO devices(user_id,name)
                        SELECT user_id,'gate-batch' FROM readers RETURNING device_id
                    )
                    INSERT INTO credential_families(device_id,transport,expires_at)
                    SELECT device_id,'web',now()+interval '1 day' FROM issued""")
                remaining = """SELECT count(*) FROM credential_families f JOIN devices d USING(device_id)
                    WHERE d.name='gate-batch' AND f.revoked_at IS NULL"""
            preview = settings()
            activation = {"revision": preview["revision"], "enabled": True, "confirm_freeze": True,
                              "expected_unbound": preview["unbound"]}
            if long:
                # The mismatch is reached only after the first full batch.
                change(dict(activation, expected_unbound=preview["unbound"]-1), 409)
                assert not settings()["enabled"] and sql(remaining) == "4100"
            before = change(activation)
            if long:
                assert sql(remaining) == "0"
                print("✓ A stale confirmation rolls back all batches, including revocations already processed.", flush=True)
            assert req(ME, still_active)["username"] == "novice"
            print("✓ Administrator recovery with missing Telegram key and preserved encrypted credentials.", flush=True)
            tg.fail["getMe"] = (401, "bad credential")
            off = change({"revision": before["revision"], "enabled": False})
            assert not off["enabled"] and off["bound"] == before["bound"]
            assert "telegram_bot" not in req(SITE)
            req(DRAFT, body=pending, status=422)
            assert client.login("reader", password) and client.login("online", password)
            assert req(USERS + "?status=telegramBlocked", operator) == []
            assert "getMe" in tg.fail
            change({"revision": off["revision"], "enabled": True, "confirm_freeze": True}, 422)
            assert not settings()["enabled"]
            cleared = req(BASE, operator, method="DELETE", body={"revision": off["revision"]})
            assert not cleared["configured"] and not cleared["enabled"] and cleared["bound"] == 0
            assert sql("SELECT count(*) FROM telegram_registrations") == "0"
            assert client.login("novice", password)
            audit = sql("SELECT details FROM account_events WHERE action LIKE 'telegram_%'")
            assert all(secret not in audit for secret in (SECRET, password, str(CHAT), racing, ticket))
            print("✓ Unbinding, concurrent one-use proof, offline disable, preserved accounts and redacted audit.", flush=True)
        for private in (password, SECRET, racing, ticket, codes[0]["code"]):
            assert private not in (work/"api.log").read_text()


def stress(client, sql, tg, password):
    # Separate Telegram chats and web requests, one login identity each.
    peers = list(range(CHAT+100, CHAT+120))
    for peer in peers:
        tg.message("/bind", sender=peer)
    receipts = [tg.response_card("绑定码") for _ in peers]
    assert {row["chat_id"] for row in receipts} == set(peers)

    def register(card):
        other = Client(client.port)
        try:
            name = f'new{card["chat_id"]}'
            proof = {"code": button(card, "复制绑定码", "copy_text")["text"]}
            other.request(JOIN, body={"username": name, "password": password, "telegram": proof}, status=201)
        finally:
            other.http.close()

    with ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(register, receipts))
    for _ in peers:
        row = tg.response_card("注册并绑定成功")
        assert f'new{row["chat_id"]}' in row["text"]
    assert sql("SELECT count(*) FROM telegram_registrations b JOIN users u USING(user_id) WHERE u.username LIKE 'new%' AND u.username='new'||b.chat_id") == str(len(peers))
    print("✓ Parallel enrollment and receipt isolation across 20 private chats.", flush=True)


def upgrade_binding(env, sql):
    # Populated 0056 installations must keep their exact encryption context,
    # lease revision, existing bindings and unclaimed login credentials.
    sql("""
        INSERT INTO users(username,password_hash,is_operator)
        VALUES ('testadmin','$argon2id$fixture',true),('oldreader','$argon2id$fixture',false);
        UPDATE telegram_settings SET owner_id=(SELECT user_id FROM users WHERE username='testadmin'),
          chat_id=1234,bot_id=1234,username='fixture_bot',token_ciphertext=decode(repeat('f0',64),'hex'),
          enabled=true,enabled_at=now(),revision=17,next_update=330,commands=15,sent=14;
        INSERT INTO telegram_registrations(bot_id,chat_id,stage,user_id,expires_at,registered_at)
          SELECT 1234,4001,'complete',user_id,now()+interval '10 minutes',now() FROM users WHERE username='oldreader';
        INSERT INTO telegram_registrations(bot_id,chat_id,stage,expires_at,code_hash)
          VALUES (1234,4002,'bind',now()+interval '10 minutes',sha256('code'::bytea));
    """)
    settings = """SELECT revision,enabled,owner_id,chat_id,bot_id,username,token_ciphertext,
                  enabled_at,next_update,commands,sent FROM telegram_settings"""
    registrations = """SELECT flow_id,bot_id,chat_id,user_id,stage,registered_at,code_hash,expires_at
                       FROM telegram_registrations ORDER BY chat_id"""
    frozen = [sql(q) for q in [settings, registrations]]
    for _ in range(2):
        run(BIN/"audiobook-api", "migrate", env=env)
        grant_roles(sql)
        assert [sql(q) for q in [settings, registrations]] == frozen
        assert sql("SELECT menu IS NULL AND community IS NULL FROM telegram_settings") == "t"
        assert sql("SELECT count(*) FROM telegram_registrations WHERE community_next_at IS NOT NULL OR community_frozen_at IS NOT NULL") == "0"
        assert sql("SELECT count(*) FROM telegram_registrations WHERE expiry_opt_in OR reminded_for IS NOT NULL") == "0"
        assert sql("SELECT telegram_access_allowed(user_id) FROM users WHERE username='oldreader'", "-U", "ab_api") == "t"
        assert sql("SELECT has_any_column_privilege('ab_worker','telegram_settings','SELECT')") == "f"
    print("✓ Upgrade from 0056 preserves encrypted credentials, enforcement, bindings and pending codes without opt-ins.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--long", action="store_true")
    args = parser.parse_args()
    if args.long:
        with (
            tempfile.TemporaryDirectory(prefix="audnext-tg-upgrade-") as directory,
            cluster(Path(directory), through=56) as pair,
        ):
            upgrade_binding(*pair)
    binary = fixture_exe()
    with tempfile.TemporaryDirectory(prefix="audnext-telegram-") as directory:
        work = Path(directory)
        with cluster(work) as pair:
            check(work, *pair, binary, args.long)
