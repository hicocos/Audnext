"""Real HTTPS edge, authenticated media ranges and download accounting on loopback."""
import http.client
from http.cookies import SimpleCookie
import json
from pathlib import Path
import secrets
import signal
import ssl
import subprocess
import sys
import tempfile
import uuid

from backend_support import BIN, REPO, Client, cluster, free_port, process, run, server, wait_for
from playback import seed


class Browser(Client):
    def __init__(self, port, cert):
        self.port = port
        context = ssl.create_default_context(cafile=cert)
        self.http = http.client.HTTPSConnection("127.0.0.1", port, context=context, timeout=10)
        self.cookies = {}

    def raw(self, *args, headers=None, **kwargs):
        return super().raw(*args, **kwargs, headers={"Host": "localhost", **self.cookies, **(headers or {})})

    def sign_in(self, password):
        data, headers = self.raw("/api/v1/auth/login",
                                 body=dict(username="listener", password=password,
                                           transport="web", device_name="Browser"))
        cookies = SimpleCookie()
        for value in headers.get_all("Set-Cookie"):
            cookies.load(value)
        access = cookies["__Secure-audiobook-access"]
        assert access["secure"] and access["httponly"] and access["samesite"] == "Strict"
        self.cookies["Cookie"] = f"{access.key}={access.value}"
        return json.loads(data)["device"]["device_id"]


def check(work, env, sql):
    password = secrets.token_urlsafe(24)
    run(BIN / "audiobook-api", "bootstrap-user", "listener", env=env, input=password)
    item, version, track = seed(work, sql, 2)
    state, web = work / "state", work / "web"
    state.mkdir()
    web.mkdir()
    # These synthetic media bytes must be accessible to a dropped-privilege
    # Nginx worker even if the caller uses a restrictive umask.
    for folder in (state, work / "media", track.parent):
        folder.chmod(0o711)
    for path in track.parent.iterdir():
        path.chmod(0o644)
    journal = state / "download-completions.log"
    journal.touch()
    env.update(AB_NGINX_DOWNLOAD_LOG=str(journal), AB_NGINX_EDGE_ID="isolated-test")
    cert, key = work / "cert.pem", work / "key.pem"
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-x509", "-days", "1",
        "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1,DNS:localhost",
        "-out", cert, "-keyout", key, stderr=subprocess.DEVNULL)
    with server(work, env) as api:
        port = free_port()
        config = state / "nginx.conf"
        run(sys.executable, REPO / "deploy/render-nginx.py", "--state", state, "--web", web,
            "--media", work / "media", "--cert", cert, "--key", key, "--server-name", "localhost",
            "--listen", f"127.0.0.1:{port}", "--upstream", f"127.0.0.1:{api.port}", "--output", config)
        args = ["-e", "stderr", "-p", str(state) + "/", "-c", config]
        run("nginx", *args, "-t", env=env)
        with process("nginx", env, state / "console", *args, "-g", "daemon off;") as edge:
            browser = Browser(port, cert)
            try:
                def listening():
                    assert edge.poll() is None
                    try:
                        browser.request("/readyz")
                        return True
                    except ConnectionRefusedError:
                        browser.http.close()
                        return False

                wait_for(listening, True)
                assert edge.poll() is None
                device = browser.sign_in(password)
                media(browser, sql, item, version, device, track)
                downloads(browser, sql, item, version, track, edge, journal)
                log = (state / "nginx-access.jsonl").read_text()
                assert password not in log and str(item) not in log and browser.cookies["Cookie"] not in log
                entries = [json.loads(line) for line in log.splitlines()]
                assert any(e["status"] == 304 and e["result"] == "success" for e in entries)
            finally:
                browser.http.close()
    print("HTTPS, authenticated media, validators, range handoff, journal rotation and download leases passed")


def media(browser, sql, item, version, device, path):
    create = dict(device_id=device, item_id=item, preference="direct_only",
                  capabilities=dict(formats=[dict(container="mp3", codec="mp3")], hls=False))
    create_path = "/api/v1/playback/sessions"
    browser.raw(create_path, headers={"Origin": "https://example.invalid"}, body=create, status=403)
    session = browser.request(create_path, body=create, status=201)
    track = session["resources"][-1]
    url, etag, content = track["url"], track["etag"], path.read_bytes()
    browser.raw(f"/_internal_media/tracks/{path.name}", status=404)
    browser.raw(url, headers={"Cookie": ""}, status=401)
    browser.raw(url, token="wrong-channel", status=403)
    data, headers = browser.raw(url, headers={"Sec-Fetch-Dest": "audio"})
    assert data == content and headers["ETag"] == etag
    assert headers["Accept-Ranges"] == "bytes" and headers["Content-Type"] == "audio/mpeg"
    assert headers["X-Content-Type-Options"] == "nosniff" and uuid.UUID(headers["X-Request-ID"])
    assert headers["Cache-Control"] == "private, no-store"
    assert "Content-Encoding" not in headers and "X-Accel-Redirect" not in headers
    for value, start, end in [("1-2", 1, 2), ("-2", 2, 3), ("3-", 3, 3)]:
        data, headers = browser.raw(url, headers={"Range": "bytes=" + value, "If-Range": etag}, status=206)
        assert headers["Content-Range"] == f"bytes {start}-{end}/4"
        assert data == content[start:end+1] and headers["ETag"] == etag
    assert browser.raw(url, headers={"Range": "bytes=1-2", "If-Range": "W/" + etag})[0] == content
    data, headers = browser.raw(url, headers={"Range": "bytes=4-"}, status=416)
    assert headers["Content-Range"] == "bytes */4" and json.loads(data)["request_id"] == headers["X-Request-ID"]
    data, headers = browser.raw(url, headers={"Range": "bytes=1-2"}, method="HEAD")
    assert data == b"" and headers["Content-Length"] == "4"
    data, headers = browser.raw(url, headers={"If-None-Match": "W/" + etag}, status=304)
    assert not data and headers["ETag"] == etag and headers["Cache-Control"] == "private, no-store"
    sql("UPDATE library_grants SET can_play=false")
    browser.raw(url, headers={"If-None-Match": etag}, status=403)
    sql("UPDATE library_grants SET can_play=true")


def downloads(browser, sql, item, version, path, edge, journal):
    manifest = browser.request(f"/api/v1/items/{item}/media-versions/{version}/download")
    file = manifest["files"][-1]
    url, content = file["url"], path.read_bytes()
    browser.raw(url, method="HEAD")
    browser.raw(url, headers={"If-None-Match": file["etag"]}, status=304)
    def check_transfers():
        return sql("SELECT count(*) FROM download_transfers")

    def check_slots():
        return sql("SELECT count(*) FROM active_account_downloads")

    assert check_transfers() == check_slots() == "0"
    rotated = journal.with_suffix(".log.1")
    journal.rename(rotated)
    journal.touch()
    data, headers = browser.raw(url, headers={"Range": "bytes=-1"}, status=206)
    assert data == content[-1:] and headers["Content-Disposition"] == "attachment"
    wait_for(check_transfers, "0")
    assert check_slots() == "1"
    assert any(json.loads(line)["status"] == "206" for line in rotated.read_text().splitlines())
    edge.send_signal(signal.SIGUSR1)

    def reopened():
        browser.raw(url, headers={"If-None-Match": file["etag"]}, status=304)
        return journal.stat().st_size > 0

    wait_for(reopened, True)
    data, headers = browser.raw(url)
    assert data == content and headers["Cache-Control"] == "private, no-store"
    wait_for(check_slots, "0")
    assert check_transfers() == "0"
    # Multiple completions can be consumed in one journal read. Lease
    # disposition follows the order of the requests, never their UUID sort.
    partial = {"Range": "bytes=0-1"}
    for finish_partial in (True, False):
        for _ in range(8):
            browser.raw(url, headers=partial, status=206)
            browser.raw(url)
        if finish_partial:
            browser.raw(url, headers=partial, status=206)
        wait_for(check_transfers, "0")
        assert check_slots() == ("1" if finish_partial else "0")
    sql("DELETE FROM library_downloaders")
    browser.raw(url, headers={"Range": "bytes=-1"}, status=403)
    assert check_slots() == "0"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-edge-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings)
