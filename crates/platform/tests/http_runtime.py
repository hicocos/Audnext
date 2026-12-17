"""Loopback checks for admission, request limits, identity and error responses."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import threading
import time
import uuid

from backend_support import BIN, PG, Client, cluster, run, server


def concurrent_readiness(port):
    gate = threading.Barrier(16, timeout=5)
    def probe(_):
        client = Client(port)
        try:
            gate.wait()
            assert client.request("/readyz")["status"] == "ready"
        finally:
            client.http.close()
    with ThreadPoolExecutor(max_workers=16) as pool:
        list(pool.map(probe, range(16)))


def revoke_while_waiting(env, sql, port, token):
    # Hold the account row to put an ordinary write between authentication
    # and its transaction-level identity check. Revoke before releasing it.
    def update():
        writer = Client(port)
        try:
            return writer.request("/api/v1/me/preferences", token, method="PUT", status=401,
                                  body={"theme": "light", "font_size": 110})
        finally:
            writer.http.close()

    with subprocess.Popen([PG / "psql", "-XqAt", "-v", "ON_ERROR_STOP=1"], text=True, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as held:
        held.stdin.write("BEGIN; SELECT 1 FROM users WHERE username='reader' FOR NO KEY UPDATE;\n")
        held.stdin.flush()
        assert held.stdout.readline().strip() == "1"
        with ThreadPoolExecutor(max_workers=1) as pool:
            result = pool.submit(update)
            deadline = time.monotonic() + 2
            while sql("""SELECT count(*) FROM pg_stat_activity WHERE usename='ab_api'
                       AND wait_event_type='Lock'""", "-U", "postgres") != "1":
                if time.monotonic() >= deadline:
                    raise AssertionError("request did not wait for account writer")
                time.sleep(.02)
            held.communicate("UPDATE credential_families SET revoked_at=clock_timestamp(); COMMIT;\n", timeout=3)
            assert result.result()["code"] == "UNAUTHENTICATED"
    assert sql("SELECT preferences->>'theme' FROM users WHERE username='reader'") == "dark"


def admin_writes(c, env, sql, password):
    admin = c.login("operator", password)
    rules = c.request("/api/v1/admin/rules", admin)
    edited = dict(rules, name="Test library")
    saved = c.request("/api/v1/admin/rules", admin, body=edited, method="PUT")
    assert saved == dict(edited, version=rules["version"] + 1)
    c.request("/api/v1/admin/rules", admin, body=edited, method="PUT", status=409)
    assert sql("SELECT count(*) FROM account_events WHERE action='site_rules_updated'") == "1"
    ids = {name: sql(f"SELECT user_id FROM users WHERE username='{name}'") for name in ("reader", "operator")}
    prefix = "/api/v1/admin/users/"
    reader = prefix + ids["reader"]
    for who, status in [(ids["operator"], 403), (str(uuid.uuid4()), 404)]:
        c.request(prefix + who + "/recovery", admin, method="POST", status=status)
        c.request(prefix + who + "/state", admin, method="PUT", body={"disabled": True}, status=status)
        c.request(prefix + who + "/revoke-devices", admin, method="POST", status=status)
    for disabled in (True, True, False, False):
        c.request(reader + "/state", admin, method="PUT", body={"disabled": disabled}, status=204)
        if disabled:
            c.request(reader + "/recovery", admin, method="POST", status=403)
    assert sql("SELECT count(*) FROM account_events WHERE action IN ('account_disabled','account_restored')") == "2"
    cli_code = run(BIN / "audiobook-api", "account-reset", "reader", env=env).splitlines()[-1]
    recovery = c.request(reader + "/recovery", admin, method="POST")
    assert recovery["expires_in_seconds"] == 1800 and recovery["code"] != cli_code
    credentials = dict(username="reader", password=secrets.token_urlsafe(24))
    for code, status in [(cli_code, 401), (recovery["code"], 204), (recovery["code"], 401)]:
        c.request("/api/v1/auth/recover", body=dict(credentials, code=code), status=status)
    token = c.login(**credentials)
    c.request(reader + "/revoke-devices", admin, method="POST", status=204)
    c.request("/api/v1/me", token, status=401)


def check(work, env, sql):
    api = BIN / "audiobook-api"
    # Startup must reject pipes and oversized DSN files without logging contents.
    fifo, large = work / "dsn-pipe", work / "dsn-too-large"
    os.mkfifo(fifo)
    marker = secrets.token_urlsafe(24)
    large.write_text(marker + "x" * (128 * 1024))
    for path in (fifo, large):
        test_env = dict(env, AB_MIGRATE_DATABASE_URL_FILE=str(path))
        del test_env["AB_MIGRATE_DATABASE_URL"]
        result = subprocess.run([api, "migrate"], env=test_env, text=True, capture_output=True, timeout=3)
        log = result.stdout + result.stderr
        assert result.returncode == 1 and "could not read AB_MIGRATE_DATABASE_URL_FILE" in log
        assert marker not in log
    # An unusable tool must not hang startup while fingerprinting FFmpeg.
    with server(work, dict(env, AB_FFMPEG=str(fifo))) as probe:
        assert probe.request("/healthz")["status"] == "alive"
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "reader", env=env, input=password)
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=password)
    metrics = run(api, "metrics-token", env=env).splitlines()[-1]
    dsn = work / "dsn"
    dsn.write_text(env.pop("AB_API_DATABASE_URL") + "\n")
    dsn.chmod(0o600)
    link = work / "mounted-dsn"
    link.symlink_to(dsn)
    env.update(AB_API_DATABASE_URL_FILE=str(link), AB_HTTP_BODY_BYTES="1024",
               AB_HTTP_INFLIGHT="1", AB_HTTP_WAITING="1", AB_HTTP_QUEUE_MS="60",
               AB_DB_LOCK_MS="3000", AB_DB_STATEMENT_MS="4000", AB_HTTP_REQUEST_MS="5000",
               AB_DRAIN_MS="6000")
    prefs = "/api/v1/me/preferences"
    with server(work, env) as c:
        site, headers = c.raw("/api/v1/site")
        assert "geetest" not in json.loads(site)
        assert headers["Cache-Control"] == "no-store" and uuid.UUID(headers["X-Request-ID"])
        missing, headers = c.raw("/unknown-route", status=404)
        assert json.loads(missing)["request_id"] == headers["X-Request-ID"]
        assert headers["X-Error-Code"] == "NOT_FOUND"
        assert not c.raw("/unknown-route", method="HEAD", status=404)[0]
        assert c.raw("/api/v1/me", status=401)[1]["WWW-Authenticate"].startswith("Bearer ")
        login = {"transport": "bearer", "username": "reader", "password": password, "device_name": "client"}
        auth = c.request("/api/v1/auth/login", body=login)
        original = auth["access_token"]
        refresh = {"refresh_token": auth["refresh_token"]}
        rotated = c.request("/api/v1/auth/refresh", body=refresh)
        token = rotated["access_token"]
        c.request("/api/v1/me", original, status=401)
        c.request("/api/v1/auth/refresh", body=refresh, status=401)
        c.request("/api/v1/admin/rules", token, status=403)
        values = {"theme": "dark", "font_size": 105}
        assert c.request(prefs, token, body=values, method="PUT") == values
        stamp = sql("SELECT xmin FROM users WHERE username='reader'")
        assert c.request(prefs, token, body=values, method="PUT") == values
        assert sql("SELECT xmin FROM users WHERE username='reader'") == stamp
        for path, method in [(prefs, "PUT"), ("/api/v1/sync/batches", "POST"),
                             ("/api/v1/auth/refresh", "POST")]:
            body, headers = c.raw(path, token, body="x" * 1024, method=method, status=413)
            assert json.loads(body)["code"] == "BODY_TOO_LARGE" and headers["Connection"] == "close"
        # Send just the headers. If the server rejects an unsupported payload
        # immediately, HTTP/1 clients need to know they cannot reuse its socket.
        for headers in [{"Content-Encoding": "gzip"}, {"Content-Type": "text/plain"}]:
            c.http.putrequest("PUT", prefs)
            c.http.putheader("Authorization", "Bearer " + token)
            c.http.putheader("Content-Length", "64")
            for name, value in {"Content-Type": "application/json", **headers}.items():
                c.http.putheader(name, value)
            c.http.endheaders()
            with c.http.getresponse() as res:
                assert res.status == 415 and res.will_close
                assert json.loads(res.read())["code"] == "UNSUPPORTED_MEDIA_TYPE"
            assert c.request("/healthz")["status"] == "alive"
        c.request(prefs, token, body=dict(values, extra=1), method="PUT", status=422)
        c.request("/metrics", token, status=401)

        # Keep a single slot busy while checking the waiting budget. Health
        # probes must remain available, and both gauges return to baseline.
        blocked = http.client.HTTPConnection("127.0.0.1", c.port, timeout=5)
        try:
            blocked.putrequest("PUT", prefs)
            blocked.putheader("Content-Type", "application/json")
            blocked.putheader("Content-Length", "2")
            blocked.putheader("Authorization", "Bearer " + token)
            blocked.endheaders()
            blocked.send(b"{")
            time.sleep(.08)
            assert c.request("/healthz")["status"] == "alive"
            assert c.request("/readyz")["status"] == "ready"
            overload, h = c.raw("/api/v1/site", status=503)
            assert h["Retry-After"] == "1" and json.loads(overload)["code"] == "TEMPORARY_UNAVAILABLE"
            blocked.send(b"}")
            with blocked.getresponse() as res:
                assert res.status == 422
                res.read()
        finally:
            blocked.close()
        concurrent_readiness(c.port)
        sql("REVOKE SELECT ON builtin_plugins FROM ab_api")
        c.request("/readyz", status=503)
        sql("GRANT SELECT ON builtin_plugins TO ab_api")
        concurrent_readiness(c.port)
        report = c.raw("/metrics", metrics)[0].decode()
        for line in ['ab_http_unavailable_total{cause="queue_timeout"} 1',
                     'ab_http_unavailable_total{cause="database_privileges"} 1',
                     'ab_http_waiting 0', 'ab_http_inflight 1']:
            assert line in report, line
        revoke_while_waiting(env, sql, c.port, token)
        admin_writes(c, env, sql, password)
        assert c.request("/api/v1/site")["web_playback"] is True
    log = (work / "api.log").read_text()
    assert all(value not in log and value not in report for value in (metrics, password, token, original, auth["refresh_token"]))
    assert '"event":"drained"' in log
    print("Body limits, refresh rotation, revocation during lock waits, overload, probes, metrics and drain passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-runtime-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings)
