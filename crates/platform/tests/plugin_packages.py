"""Disposable registry, media channel policies and playback in two API processes."""
import base64
from hashlib import sha256
from http.cookies import SimpleCookie
import io
import json
from pathlib import Path
import secrets
import subprocess
import tempfile
import uuid
import zipfile

from backend_support import AppConnection, BIN, Client, REPO, cluster, run, server
from playback import seed

PACKAGES = "/api/v1/admin/plugin-packages"
SESSIONS = "/api/v1/playback/sessions"
SITE = "/api/v1/site"


def inspect(client, operator, raw, **kwargs):
    return client.request(PACKAGES + "/inspect", operator, body={"package": raw}, **kwargs)


def install(client, operator, raw, installed=None, *, confirm_risk=False, confirm_expansion=False, **kwargs):
    body = {
        "package": raw, "digest": sha256(raw.encode()).hexdigest(),
        "expected_revision": installed["revision"] if installed else None,
    }
    if confirm_risk:
        body["confirm_access_risk"] = True
    if confirm_expansion:
        body["confirm_expansion"] = True
    return client.request(PACKAGES, operator, body=body, **kwargs)


def toggle(client, operator, row, *, confirm_risk=False, **kwargs):
    body = dict(expected_revision=row["revision"], enabled=not row["enabled"])
    if confirm_risk:
        body["confirm_access_risk"] = True
    return client.request(PACKAGES + "/" + row["id"], operator, method="PUT",
                          body=body, **kwargs)


def remove(client, operator, row, status=204):
    return client.request(PACKAGES + "/" + row["id"], operator, method="DELETE",
                          headers={"If-Match": '"' + row["revision"] + '"'}, status=status)


def configure(client, operator, row, settings, **kwargs):
    return client.request(PACKAGES + "/" + row["id"] + "/settings", operator, method="PUT",
                          body=dict(settings=settings, expected_revision=row["revision"]), **kwargs)


def fixture():
    return dict(schema_version=2, id="test-channels", name="权限测试", description="临时策略", version="1.0.0",
                author="Test", permissions=["media.restrict"], endpoints=[],
                media=dict(playback=["bound_app"], download=["bound_app"], active_session=True, message="测试提示"))


def archive(entries, compression=zipfile.ZIP_DEFLATED):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", compression=compression) as z:
        for path, data in entries:
            z.writestr(path, data)
    return buffer.getvalue()


def bundles(client, operator):
    def check(data, status=200, **extra):
        return client.request(PACKAGES + "/inspect", operator, status=status,
                              body=dict(archive=base64.b64encode(data).decode(), **extra))

    raw = json.dumps(fixture(), ensure_ascii=False)
    expected = sha256(raw.encode()).hexdigest()
    name = "扩展/one.abplugin.json"
    for codec in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
        data = archive([("扩展/", ""), (name, raw), ("tool.py", "never run"), ("notes.json", "{}")], codec)
        digest = sha256(data).hexdigest()
        result = check(data, sha256=digest.upper())
        assert result["verified_digest"] and result["file_digest"] == digest
        assert result["file_bytes"] == len(data) and result["manifest_path"] == name
        assert result["raw"] == raw and result["package"]["digest"] == expected
        assert "never run" not in json.dumps(result)
        assert check(data, 409, sha256=expected)["code"] == "PLUGIN_DIGEST_MISMATCH"
    assert check(archive([(name, "a" * 16385)]), 413)
    for entries in [[("plain.json", raw)], [(name, raw), ("two.abplugin.json", raw)]]:
        assert check(archive(entries), 422)["code"] == "PLUGIN_MANIFEST_COUNT"
    stored = archive([(name, raw)], zipfile.ZIP_STORED)
    for data in [b"not a ZIP", stored[:44], stored.replace(b"test-channels", b"tast-channels"),
                 archive([("../one.abplugin.json", raw)]), archive([("C:/one.abplugin.json", raw)]),
                 archive([("dir/\u202eone.abplugin.json", raw)]),
                 archive([(name, raw)] + [(str(i), b"") for i in range(32)])]:
        assert check(data, 422)["code"] == "INVALID_PLUGIN_ARCHIVE"
    assert check(stored + bytes(128 * 1024), 413)
    assert check(stored, 422, sha256="wrong")["code"] == "INVALID_PLUGIN_DIGEST"
    assert client.request(PACKAGES + "/inspect", operator, body=dict(package=raw, sha256=expected))["verified_digest"]
    bom = "\ufeff" + raw + "\r\n"
    bom_digest = sha256(bom.encode()).hexdigest()
    assert inspect(client, operator, bom)["package"]["digest"] == bom_digest
    assert check(archive([(name, bom)]))["raw"] == bom
    assert check(archive([(name, bom)]))["package"]["digest"] == bom_digest
    assert client.request(PACKAGES + "/inspect", operator, body=dict(package=raw, sha256="0"*64), status=409)
    assert client.request(PACKAGES + "/inspect", operator, body=dict(package=raw, archive=""), status=422)
    assert client.request(PACKAGES, operator)["items"] == []
    return stored


def registry(client, operator, token):
    link = PACKAGES + "/inspect/link"
    # The operator and origin checks can reject a POST before its body arrives.
    # HTTP/1 must not advertise a closing connection as reusable.
    for credential, status, origin in [(None, 401, "https://localhost"), (token, 403, "https://localhost"),
                                       (operator, 403, "https://other.invalid")]:
        _, headers = client.raw(link, credential, body={"url": "invalid"}, headers={"Origin": origin}, status=status)
        assert headers["Connection"] == "close"
    for url in ["http://files.example.org/package", "https://127.0.0.1", "https://host.local/package",
                "https://[::1]/", "https://user:secret@files.example.org/a", "https://127.1:8080/a",
                "https://files.example.org/a#sha256=123", "https://files.example.org/\u202eevil"]:
        assert client.request(link, operator, body=dict(url=url), status=422)["code"] == "INVALID_PLUGIN_LINK"
    conflicting = dict(url="https://example.org/one.zip#sha256=" + "1" * 64, sha256="0" * 64)
    assert client.request(link, operator, body=conflicting, status=409)["code"] == "PLUGIN_DIGEST_MISMATCH"
    assert client.request(PACKAGES, operator)["items"] == []
    manifest = fixture()
    media = manifest["media"]
    example = (REPO / "docs/plugins/catalog-export.abplugin.json").read_text()
    for invalid in [
            dict(manifest, schema_version=1), dict(manifest, permissions=["catalog.read"]),
            dict(manifest, name="name\u202eabc"), dict(manifest, author="\u2066user"),
            dict(manifest, media=[[], [], True, "bad"]), dict(manifest, media=None),
            dict(manifest, media=dict(media, extra=False)), dict(manifest, media=dict(media, message="")),
            dict(manifest, media=dict(media, playback=["public_api"])),
            dict(manifest, media=dict(media, download=["audiobookshelf", "audiobookshelf"])),
            dict(manifest, media=dict(media, playback=["app", "bound_app"])),
            dict(manifest, media=dict(media, playback=["web", "web"])),
            dict(manifest, endpoints=json.loads(example)["endpoints"]),
            dict(json.loads(example), media=None)]:
        assert inspect(client, operator, json.dumps(invalid), status=422)["code"] == "INVALID_PLUGIN_PACKAGE"
    duplicate = json.dumps(manifest).replace('"active_session": true', '"active_session": true,"active_session": false')
    allowed = dict(manifest, media=dict(media, download=["audiobookshelf"]))
    assert inspect(client, operator, json.dumps(allowed))["package"]["media"]["download"] == ["audiobookshelf"]
    inspect(client, operator, duplicate, status=422)
    inspect(client, operator, "x"*16385, status=413)
    info = inspect(client, operator, example)
    assert info["action"] == "install" and info["installed"] is None
    assert info["package"]["digest"] == sha256(example.encode()).hexdigest()
    catalog = install(client, operator, example)
    assert not catalog["enabled"] and "media" not in catalog
    catalog = toggle(client, operator, catalog)
    client.request("/extensions/" + catalog["id"] + "/books", token)
    configure(client, operator, catalog, {}, status=422)
    changed = json.dumps(dict(manifest, id=catalog["id"], version="100.0.0"))
    assert inspect(client, operator, changed)["action"] == "permission_conflict"
    assert install(client, operator, changed, catalog, status=409)["code"] == "PLUGIN_PERMISSION_CONFLICT"
    updated = install(client, operator, json.dumps(dict(json.loads(example), version="100.0.0")), catalog)
    assert not updated["enabled"]
    remove(client, operator, updated)
    print("Operator, origin, link validation, typed manifests and catalog compatibility passed", flush=True)


def run_policy(work, env, sql, raw):
    password = secrets.token_urlsafe(24)
    run(BIN / "audiobook-api", "bootstrap-user", "owner", "--operator", env=env, input=password)
    run(BIN / "audiobook-api", "bootstrap-user", "listener", env=env, input=password)
    item, version, _ = seed(work, sql, 2)
    sql("UPDATE access_group_limits SET device_limit=10")
    socket = work / "app"
    socket.mkdir(mode=0o700)
    # Share the disposable database role’s eight connections across the two API processes.
    env = dict(env, AB_API_INSTANCES="2", AB_API_DB_CONNECTIONS="4")
    admin_work = work / "control"
    admin_work.mkdir()
    with server(admin_work, env) as control, server(work, dict(env, AB_APP_SOCKET_DIR=str(socket))) as public:
        app = Client(public.port)
        app.http = AppConnection(socket / "app.sock")
        operator = control.login("owner", password)
        assert control.request(PACKAGES, operator)["app_listener"] is False
        assert public.request(PACKAGES, operator)["app_listener"] is True
        creds = dict(username="listener", password=password, device_name="API")
        auth = public.request("/api/v1/auth/login", body=dict(creds, transport="bearer"))
        token, device = auth["access_token"], auth["device"]["device_id"]
        app_headers = {"X-Audiobook-Client-DN": "CN=" + device}
        registry(control, operator, token)
        stored = bundles(control, operator)
        cmd = [BIN / "audiobook-api", "install-package", sha256(stored).hexdigest()]
        result = subprocess.run(cmd, input=stored, env=env, check=True, capture_output=True)
        assert b"enabled=false" in result.stdout
        zipped, = control.request(PACKAGES, operator)["items"]
        assert zipped["digest"] == sha256(json.dumps(fixture(), ensure_ascii=False).encode()).hexdigest()
        remove(control, operator, zipped)
        local = json.dumps(dict(fixture(), id="local-install"))
        digest = sha256(local.encode()).hexdigest()
        command = [BIN / "audiobook-api", "install-package", digest]
        assert subprocess.run(command, input=local+" ", env=env, capture_output=True, text=True).returncode != 0
        assert not control.request(PACKAGES, operator)["items"]
        assert "enabled=false" in run(*command, input=local, env=env)
        installed, = control.request(PACKAGES, operator)["items"]
        assert not installed["enabled"] and installed["digest"] == digest
        assert subprocess.run(command, input=local, env=env, capture_output=True, text=True).returncode != 0
        remove(control, operator, installed)
        login, cookies = public.raw("/api/v1/auth/login", body=dict(creds, transport="web"))
        web = json.loads(login)["device"]["device_id"]
        cookie = SimpleCookie()
        for value in cookies.get_all("Set-Cookie"):
            cookie.load(value)
        access = cookie["__Secure-audiobook-access"]
        browser = {"Cookie": f"{access.key}={access.value}"}
        create = dict(device_id=web, item_id=item, preference="direct_only",
                      capabilities=dict(formats=[dict(container="mp3", codec="mp3")], hls=False))
        key = {"Idempotency-Key": str(uuid.uuid4()), **browser}
        session = public.request(SESSIONS, headers=key, body=create, status=201)
        old = session["session"]
        old_path = SESSIONS + "/" + old["session_id"]
        audio = session["resources"][0]["url"]
        details = "/api/v1/items/" + item
        manifest = f"{details}/media-versions/{version}/download"
        download = public.request(manifest, headers=browser)["files"][0]["url"]
        public.raw(audio, headers=browser)
        assert public.request(SITE)["web_playback"]
        abs_token = public.login("listener", password, abs_client=True)
        abs_path = "/abs/api/items/" + item + "/play"
        abs_play = app.request(abs_path, abs_token, body={})
        ino = abs_play["libraryItem"]["libraryFiles"][0]["ino"]
        abs_download = f"/abs/api/items/{item}/file/{ino}/download"
        assert public.request("/abs/api/me",abs_token)["permissions"]["download"]
        public.raw(abs_download, abs_token, method="HEAD")
        abs_track = "/abs" + abs_play["audioTracks"][0]["contentUrl"]
        app.raw(abs_track, abs_token)
        player_track = abs_track.replace("/abs/api/", "/abs/public/")
        public.raw(player_track)
        info = inspect(control, operator, raw)
        assert info["action"] == "install"
        mismatch = dict(package=raw+" ", digest=info["package"]["digest"], expected_revision=None)
        assert control.request(PACKAGES, operator, body=mismatch, status=409)["code"] == "PLUGIN_DIGEST_MISMATCH"
        off = install(control, operator, raw)
        assert not off["enabled"] and public.request(SITE)["web_playback"]
        assert inspect(control, operator, raw)["action"] == "unchanged"
        route = PACKAGES + "/" + off["id"]
        check = route + "/readiness"
        control.request(check, status=401)
        control.request(check, token, status=403)
        assert control.request(route, token, method="PUT", body={}, status=403)
        for invalid in [{"message": "bad\nmessage"}, {"open_url": "javascript:alert(1)"},
                        {"open_url": "https://{item_id}.example.org/"}, {"download_url": "https://admin@example.org"},
                        {"download_url": "https://example.org/{item_id}"}, {"download_url": "http://example.org"},
                        {"download_url": "https://example.org/#x\\y"}, [], {"media": {}},
                        {"description": "x"*181}, {"open_label": "x"*13}, {"download_label": "x\n"},
                        {"qr_mode": "book"}, {"android_url": "https://example.org/?ToKen=private"},
                        {"ios_url": "https://example.org/?%73ig=private"},
                        {"open_url": "https://example.org/#/books/{item_id}?%73ig=private"},
                        {"download_url": "https://example.org/#id_token=private"},
                        {"ios_url": "https://example.org/{item_id}"}]:
            configure(control, operator, off, invalid, status=422)
        notice = {"message": "仅限授权客户端", "download_url": "https://example.org/download",
                  "open_url": "https://example.org/books/{item_id}"}
        configured = configure(control, operator, off, notice)
        assert configured["revision"] != off["revision"] and not configured["enabled"]
        assert toggle(control, operator, off, status=409)["code"] == "PLUGIN_REVISION_MISMATCH"
        sql(f"""INSERT INTO download_leases(user_id, device_id, version_id, expires_at, media_channel)
          SELECT user_id, device_id, '{version}', now()+interval '5 minutes',
              CASE WHEN device_id='{device}' THEN 'bound_app' WHEN device_id='{web}' THEN 'web' END
          FROM devices WHERE user_id=(SELECT user_id FROM users WHERE username='listener')""")
        readiness = control.request(check, operator)
        assert readiness["revision"] == configured["revision"] and not readiness["app_listener"]
        assert not readiness["recent_playback"] and readiness["needs_confirmation"]
        assert readiness["sessions_to_close"] == 2 and readiness["leases_to_release"] >= 1
        assert not readiness["web_playback"] and not readiness["web_download"]
        assert public.request(check, operator)["app_listener"]
        assert toggle(control, operator, configured, status=409)["code"] == "PLUGIN_PLAYBACK_UNVERIFIED"
        assert public.request(SITE)["web_playback"]
        on = toggle(control, operator, configured, confirm_risk=True)
        assert sql("SELECT count(*) FROM account_events WHERE action='plugin_package_enabled' AND details->>'confirmed_access_risk'='true'") == "1"
        assert sql("SELECT device_id FROM download_leases") == device
        assert on["enabled"]
        assert remove(control, operator, on, 409)["code"] == "PLUGIN_POLICY_ACTIVE"
        site = public.request(SITE)
        assert not site["web_playback"] and not site["web_download"] and site["media_notice"] == notice
        assert "media" not in site and on["id"] not in str(site)
        assert sql("SELECT count(*) FROM playback_sessions WHERE NOT closed") == "0"
        assert app.request(abs_path, abs_token, body={}, status=403)["code"] == "MEDIA_CHANNEL_RESTRICTED"
        assert app.request(abs_track, abs_token, status=403)["code"] == "MEDIA_CHANNEL_RESTRICTED"
        assert not public.request("/abs/api/me",abs_token)["permissions"]["download"]
        assert public.request(abs_download,abs_token,status=403)["code"] == "MEDIA_CHANNEL_RESTRICTED"
        assert public.request(abs_path, abs_token, body={}, status=403)["code"] == "MEDIA_CHANNEL_RESTRICTED"
        public.raw(player_track, status=404)
        assert public.request(SESSIONS, headers=key, body=create, status=403)["code"] == "MEDIA_CHANNEL_RESTRICTED"
        for suffix, method in [("", "GET"), ("/renew", "POST"), ("/playback", "POST"),
                               ("/playback?target_id=" + session["target_id"], "GET")]:
            public.request(old_path + suffix, headers=browser, method=method,
                           body={"position": old["start_position"]} if suffix == "/playback" else None, status=403)
        spoofed = {**browser, **app_headers, "User-Agent": "App", "X-Client": "app"}
        for url in [audio, download, manifest] + [
                f"/api/v1/media/{version}/{kind}/{uuid.uuid4()}" for kind in ("artifacts","manifests","segments")]:
            for method in ("GET", "HEAD"):
                _, response = public.raw(url, headers={**spoofed, "Range": "bytes=0-1", "If-None-Match": "*"},
                                         method=method, status=403)
                assert response["x-error-code"] == "MEDIA_CHANNEL_RESTRICTED"
                assert not response.get("x-accel-redirect")
            public.raw(url, token, headers=app_headers, status=403)
        assert sql("SELECT count(*) FROM download_transfers") == "0"
        for headers in [browser, spoofed]:
            rights = public.request(details, headers=headers)["permissions"]
            assert not rights["play"] and not rights["download"]
        assert public.request(old_path + "/close", headers=browser, method="POST")["state"] == "closed"
        event = dict(event_id=str(uuid.uuid4()), session_id=old["session_id"], device_id=web, sequence=1,
                     item_id=item, media_version_id=version, position=dict(old["start_position"], book_ms=30, track_ms=30),
                     action="seek", client_at=None)
        batch = dict(batch_id=str(uuid.uuid4()), branch_id=old["branch_id"], base_revision=0, events=[event])
        assert public.request("/api/v1/sync/batches", body=batch, headers=browser)["outcome"] == "applied"
        assert public.request(details+"/progress", headers=browser)["position"]["book_ms"] == 30
        print("Public playback, prior receipts, raw/derived bytes, downloads, ABS and progress passed", flush=True)
        app_create = dict(create, device_id=device)
        for bad_dn in ["", "CN=" + web, "CN=" + device + ",O=Unrelated", "OU=" + device]:
            bad = {"X-Audiobook-Client-DN": bad_dn}
            app.request(SESSIONS, token, headers=bad, body=app_create, status=403)
            app.request(manifest, token, headers=bad, status=403)
        app.raw(audio, token, headers=app_headers, status=403)
        rights = app.request(details, token, headers=app_headers)["permissions"]
        assert rights["play"] and rights["download"]
        playback = app.request(SESSIONS, token, headers=app_headers, body=app_create, status=201)
        assert playback["session"]["start_position"]["book_ms"] == 30
        app.raw(audio, token, headers=app_headers)
        app.raw(download, token, headers=app_headers, method="HEAD")
        app.request(manifest, token, headers=app_headers)
        assert not control.request(check, operator)["recent_playback"]
        opened = playback["session"]
        start = opened["start_position"]
        heard = dict(event, session_id=opened["session_id"], device_id=device, event_id=str(uuid.uuid4()),
                     position=dict(start, book_ms=330, track_ms=330), interval_start=start,
                     listened_ms=300, action="listen")
        listened = dict(batch_id=str(uuid.uuid4()), branch_id=opened["branch_id"],
                        base_revision=opened["initial_base_revision"], events=[heard])
        assert app.request("/api/v1/sync/batches", token, headers=app_headers, body=listened)["outcome"] == "applied"
        # A recent event may originate from another API process, or predate
        # removal of the App entry point on the current server.
        impact = control.request(check, operator)
        assert impact["recent_playback"] and impact["needs_confirmation"]
        assert not public.request(check, operator)["needs_confirmation"]
        off = toggle(control, operator, on)
        assert toggle(control, operator, off, status=409)["code"] == "PLUGIN_PLAYBACK_UNVERIFIED"
        on = toggle(public, operator, off)
        assert sql("SELECT count(*) FROM account_events WHERE action='plugin_package_enabled' AND details->>'confirmed_access_risk'='false'") == "2"
        extra = dict(notice, description="试听本书后继续", open_label="打开听书", download_label="获取客户端",
                     android_url="https://example.org/android", ios_url="https://example.org/ios", qr_mode="book", home_action="app")
        paused = configure(control, operator, on, dict(extra, downloads_disabled=True))
        assert public.request(SITE)["media_notice"] == extra
        assert sql("SELECT count(*) FROM download_leases") == "0"
        for url in (download, manifest):
            assert app.request(url, token, headers=app_headers, status=403)["code"] == "MEDIA_CHANNEL_RESTRICTED"
        app.raw(audio, token, headers=app_headers)
        # An old tab only knows the original three fields. It cannot remove
        # platform links, button choices or the download restriction.
        changed = dict(notice, message="旧版网页更新提示")
        still_paused = configure(control, operator, paused, changed)
        merged = dict(extra, **changed)
        assert still_paused["settings"] == dict(merged, downloads_disabled=True)
        assert public.request(SITE)["media_notice"] == merged
        app.request(manifest, token, headers=app_headers, status=403)
        resumed = configure(control, operator, still_paused, dict(downloads_disabled=False))
        assert resumed["settings"] == merged
        # A previously accepted private address must not escape in the public response.
        sql("""UPDATE plugin_packages SET settings=jsonb_set(settings, '{ios_url}',
          to_jsonb('https://example.org/#access_token=private'::text)) WHERE enabled""")
        hidden = public.request(SITE)
        assert "private" not in str(hidden) and not hidden["web_playback"] and not hidden["web_download"]
        on = configure(control, operator, resumed, dict(notice, qr_mode="download", home_action="details",
                                                      description="", open_label="", download_label="",
                                                      ios_url="", android_url=""))
        assert on["settings"] == notice and public.request(SITE)["media_notice"] == notice
        app.request(manifest, token, headers=app_headers)
        assert sql("SELECT count(*) FROM account_events WHERE action='plugin_package_downloads_changed'") == "2"
        app.raw(audio, token, headers={"X-Audiobook-Client-DN":"CN="+web}, status=403)
        assert sql("SELECT media_channel FROM playback_sessions WHERE NOT closed") == "bound_app"
        sql("DELETE FROM library_downloaders")
        app.request(manifest, token, headers=app_headers, status=403)
        app.raw(download, token, method="HEAD", headers=app_headers, status=403)
        app.raw(audio, token, headers=app_headers)
        # A live update must not reset the switch, settings or allowed sessions.
        other = install(control, operator, json.dumps(dict(fixture(), id="other-test")))
        assert control.request(PACKAGES + "/other-test/readiness", operator)["conflict"] == on["id"]
        assert toggle(control, operator, other, status=409)["code"] == "PLUGIN_POLICY_CONFLICT"
        remove(control, operator, other)
        new = json.dumps(dict(json.loads(raw), version="101.0.0"))
        update = install(control, operator, new, on)
        assert update["enabled"] and update["settings"] == notice
        assert public.request(SITE)["web_playback"] is False
        app.raw(audio, token, headers=app_headers)
        assert toggle(control, operator, on, status=409)["code"] == "PLUGIN_REVISION_MISMATCH"
        assert install(control, operator, raw, update, status=409)["code"] == "PLUGIN_VERSION_CONFLICT"
        assert sql("SELECT count(*) FROM account_events WHERE action='plugin_package_configured'") == "3"
        assert public.request(f"/api/v1/devices/{device}/revoke", headers=browser, method="POST")["revoked_at"]
        app.raw(audio, token, headers=app_headers, status=401)
        assert not control.request(check, operator)["recent_playback"]
        # Running policies cannot be weakened by a regular version update.
        relaxed = dict(json.loads(new), version="102.0.0")
        relaxed["media"].update(playback=["web", "app"], download=["web", "bound_app"], active_session=False)
        relaxed_raw = json.dumps(relaxed)
        review = inspect(control, operator, relaxed_raw)
        assert review["expansion"] == dict(playback=["web", "app"], download=["web"], removes_session_check=True)
        assert not review["needs_confirmation"]
        refused = install(control, operator, relaxed_raw, update, confirm_risk=True, status=409)
        assert refused["code"] == "PLUGIN_ACCESS_EXPANSION"
        public.raw(audio, headers=browser, status=403)
        expanded = install(control, operator, relaxed_raw, update, confirm_expansion=True)
        assert expanded["enabled"] and public.request(SITE)["web_playback"]
        public.raw(audio, headers=browser)
        assert sql("SELECT count(*) FROM account_events WHERE action='plugin_package_updated' AND details->>'confirmed_expansion'='true'") == "1"
        restricted = json.dumps(dict(json.loads(new), version="103.0.0"))
        review = inspect(control, operator, restricted)
        assert review["needs_confirmation"] and "expansion" not in review
        refused = install(control, operator, restricted, expanded, confirm_expansion=True, status=409)
        assert refused["code"] == "PLUGIN_PLAYBACK_UNVERIFIED"
        assert public.request(SITE)["web_playback"]
        update = install(control, operator, restricted, expanded, confirm_risk=True)
        assert not public.request(SITE)["web_playback"]
        off = toggle(control, operator, update)
        assert not off["enabled"] and public.request(SITE)["web_playback"]
        assert "media_notice" not in public.request(SITE)
        public.raw(audio, headers=browser)
        remove(control, operator, off)
        assert not control.request(PACKAGES, operator)["items"]
        app.http.close()
        print("Bound devices, live updates, two servers, revision checks, revocation and recovery passed", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-plugins-") as tmp:
        work = Path(tmp)
        with cluster(work) as (env, sql):
            run_policy(work, env, sql, json.dumps(fixture()))
