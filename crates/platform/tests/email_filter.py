"""Run after cargo build --locked. Uses disposable PostgreSQL and a loopback SMTP listener."""
import json
from pathlib import Path
import secrets
import socket
import tempfile
import time
import urllib.error
import urllib.request
import uuid

from backend_support import BIN, FFMPEG, FFPROBE, cluster, process, run, REPO


def check(work, env, sql):
    api = BIN / "audiobook-api"
    for folder in ("covers", "tracks"):
        (work / "media" / folder).mkdir(parents=True)
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=password)
    run(api, "bootstrap-user", "reader", env=env, input=password)
    sql("UPDATE site_rules SET registration='open',maintenance=false")
    for role in ["api", "worker"]:
        grants = REPO / f"crates/platform/queries/{role}_privileges.sql"
        assert sql(grants.read_text(), "-U", f"ab_{role}") == "t", role
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env.update(AB_PUBLIC_ORIGIN="https://localhost", AB_API_LISTEN=f"127.0.0.1:{port}",
               AB_WORKER_LISTEN="127.0.0.1:0", AB_SCAN_RECONCILE_SECONDS="0",
               AB_FFMPEG=FFMPEG, AB_FFPROBE=FFPROBE, AB_MEDIA_DIR=str(work / "media"))

    def call(path, body=None, token=None, status=200, method=None):
        headers = {"Content-Type": "application/json", "Origin": "https://localhost",
                   "Idempotency-Key": str(uuid.uuid4())}
        if token:
            headers["Authorization"] = "Bearer " + token
        req = urllib.request.Request(f"http://127.0.0.1:{port}/api/v1" + path,
            data=json.dumps(body).encode() if body is not None else None, headers=headers, method=method)
        try:
            res = urllib.request.urlopen(req, timeout=9)
        except urllib.error.HTTPError as error:
            res = error
        with res:
            data = res.read()
            value = json.loads(data) if data else None
            assert res.status == status, (path, status, res.status, (value or {}).get("code"))
            return value

    def login(name):
        return call("/auth/login", dict(username=name, password=password, transport="bearer",
                                        device_name="local"))["access_token"]

    def rejected(*args, **kwargs):
        error = call(*args, status=422, **kwargs)
        assert error["code"] == "EMAIL_RESTRICTED" and "@example" not in str(error).lower(), error

    path = "/admin/smtp"
    me = "/me/email"
    with process(api, env, work / "api.log") as child, socket.socket() as smtp:
        smtp.bind(("127.0.0.1", 0))
        smtp.listen()
        smtp.settimeout(.1)
        for _ in range(120):
            assert child.poll() is None
            try:
                call("/site")
                break
            except urllib.error.URLError:
                time.sleep(.1)
        else:
            raise TimeoutError("API startup")
        operator, reader = login("operator"), login("reader")
        call(path, token=reader, status=403)
        cfg = call(path, token=operator)
        assert not cfg.pop("password_set")
        assert cfg.pop("email_filter") == dict(enabled=False, mode="allowlist", keywords="")
        cfg.update(host="127.0.0.1", port=smtp.getsockname()[1], from_address="from@other.invalid",
                   enabled=True, auth=False, registration_email_required=True)

        def save(mode, keywords, enabled=True, status=200):
            rule = dict(mode=mode, keywords=keywords, enabled=enabled)
            return call(path, dict(cfg, email_filter=rule), operator, status, "PUT")

        save("blocklist", ", ，\n", status=422)
        save("allowlist", "x" * 255, status=422)
        saved = save("allowlist", " @Example.org，   123123@,\r\n@example.ORG  ")
        assert saved["email_filter"]["keywords"] == "@Example.org\n123123@"
        assert call(path, token=operator) == saved == call(path, cfg, operator, method="PUT")
        assert "email_filter" not in call("/site")
        audit = sql("SELECT details FROM account_events WHERE action='smtp_settings_updated'")
        assert audit and "@example" not in audit.lower()
        print("✓ operator-only settings, validation, normalization, legacy PUT and privacy")

        blocked = "blocked@example.org.invalid"
        rejected("/auth/registration-code", dict(email=blocked))
        person = dict(username="reader2", password=password, email=blocked)
        rejected("/auth/join", dict(person, email_code="123456"))
        assert sql("SELECT count(*) FROM registration_codes") == "0"
        cfg["registration_email_required"] = False
        call(path, cfg, operator, method="PUT")
        rejected("/auth/join", person)
        assert sql("SELECT count(*) FROM users WHERE username='reader2'") == "0"
        call("/auth/join", dict(username="reader2", password=password), status=201)
        print("✓ registration with required or optional email, no account or code for blocked addresses")

        rejected(me, dict(email=blocked, enabled=True), reader, method="PUT")
        allowed = "ReadER@example.org"
        pending = call(me, dict(email=allowed, enabled=True), reader, method="PUT")
        assert pending["pending_email"] == allowed
        code = sql("SELECT code FROM reader_email_outbox WHERE kind='verify'")
        assert len(code) == 6
        save("blocklist", "reader")
        rejected(me + "/resend", token=reader, method="POST")
        rejected(me + "/verify", dict(code=code), reader)
        assert call(me, token=reader) == pending
        with process(BIN / "audiobook-worker", env, work / "worker.log") as worker:
            discarded = ("SELECT finished_at IS NOT NULL AND code IS NULL "
                         "FROM reader_email_outbox WHERE kind='verify'")
            for _ in range(100):
                assert worker.poll() is None
                if sql(discarded) == "t":
                    break
                time.sleep(.1)
            else:
                raise TimeoutError("worker did not discard old verification mail")
            try:
                smtp.accept()
            except TimeoutError:
                pass
            else:
                raise AssertionError("an SMTP connection was made")
        print("✓ pending address rechecked for resend, binding and worker delivery, no SMTP traffic")

        save("blocklist", "reader", enabled=False)
        call(me + "/verify", dict(code=code), reader, 204)
        save("blocklist", "reader")
        rejected(me, dict(email="ReaderNew@other.org", enabled=False), reader, method="PUT")
        bound = call(me, token=reader)
        assert bound["email"] == allowed and bound["enabled"] and bound["pending_email"] is None
        assert not call(me, dict(email=allowed, enabled=False), reader, method="PUT")["enabled"]
        assert call(me, dict(email=None, enabled=False), reader, method="PUT")["email"] is None
        print("✓ previous address preserved on rejection, preference changes and unbinding remain available")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-email-db-") as temp:
        with cluster(Path(temp)) as (env, sql):
            check(Path(temp), env, sql)
