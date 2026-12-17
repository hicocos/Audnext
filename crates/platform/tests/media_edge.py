"""Real HTTPS edge, authenticated media ranges and download accounting on loopback."""
import http.client
import gzip
import io
import zipfile
from urllib.parse import unquote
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

from backend_support import BIN, REPO, FFMPEG, Client, cluster, free_port, process, run, server, wait_for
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


def original_audio(work, env, sql, password):
    # Keep this root unreadable to Nginx. Only the authorized API should
    # open the original, even for downloads, suffix ranges and conditional GET.
    root = work / "library"
    root.mkdir(mode=0o700)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    track = root / "第一册" / "开篇 #1.mp3"
    track.parent.mkdir()
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=duration=26", "-c:a", "libmp3lame", track)
    for folder in ("tracks","covers"):
        (work / "media" / folder).mkdir(parents=True)
    api = BIN / "audiobook-api"
    run(api, "bootstrap-user", "listener", "--operator", env=env, input=password)
    library = run(api, "add-library", "listener", "Original", root, env=env).splitlines()[-1]
    sql("INSERT INTO library_downloaders(user_id,library_id) SELECT user_id,library_id FROM library_grants")
    env.update(AB_PUBLIC_ORIGIN="https://localhost", AB_SCAN_STABLE_MS="0",
               AB_WORKER_LISTEN="127.0.0.1:0", AB_SCAN_RECONCILE_SECONDS="0", AB_MEDIA_DIR=str(work / "media"))
    with process(BIN / "audiobook-worker", env, work / "worker.log"):
        job = sql(f"INSERT INTO scan_jobs(library_id,mode) VALUES('{library}','full') RETURNING job_id")
        wait_for(lambda: sql(f"SELECT state FROM scan_jobs WHERE job_id='{job}'"), "succeeded")
    assert sql("SELECT count(*) FROM media_source_tracks") == "1"
    assert sql("SELECT count(*) FROM media_contents WHERE snapshot_installed") == "0"
    assert not list((work / "media" / "tracks").glob("[0-9a-f]*"))
    item, version = sql("SELECT item_id,version_id FROM catalog_items").split("|")
    return item, version, track


def check(work, env, sql, direct=False):
    password = secrets.token_urlsafe(24)
    if direct:
        item, version, track = original_audio(work, env, sql, password)
    else:
        run(BIN / "audiobook-api", "bootstrap-user", "listener", env=env, input=password)
        item, version, track = seed(work, sql, 2)
        # Mixed tag sources in one edition. Many M4A files report only
        # "Chapter 1", despite the library having titles for every track.
        sql("""UPDATE media_tracks SET label=CASE ordinal WHEN 1 THEN '0001 礼物' ELSE '0002 黑色卡片' END;
               UPDATE media_chapters SET title='Chapter 1'""")
    run(BIN / "audiobook-api", "bootstrap-user", "absreader", env=env, input=password)
    if not direct:
        run(BIN / "audiobook-api", "bootstrap-user", "absadmin", "--operator", env=env, input=password)
    sql("""INSERT INTO library_grants(user_id,library_id,can_read,can_play)
           SELECT user_id, library_id, true, true FROM users CROSS JOIN libraries
           WHERE username='absreader' ON CONFLICT (user_id,library_id)
           DO UPDATE SET can_read=true,can_play=true;
           UPDATE builtin_plugins SET enabled=true WHERE id='audiobookshelf';""")
    state, web = work / "state", work / "web"
    state.mkdir()
    web.mkdir()
    # These synthetic media bytes must be accessible to a dropped-privilege
    # Nginx worker even if the caller uses a restrictive umask.
    for folder in (state, work / "media", work / "media/tracks"):
        folder.chmod(0o711)
    for path in ([] if direct else track.parent.iterdir()):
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
                url, etag = media(browser, sql, item, version, device, track)
                with_abs = Browser(port, cert)
                try:
                    if direct:
                        with process(BIN / "audiobook-worker",env,work/"transcode.log"):
                            abs_hls(with_abs, sql, item, work, password)
                    ticket = abs_media(with_abs, sql, item, track, password, "listener" if direct else "absadmin")
                finally:
                    with_abs.http.close()
                downloads(browser, sql, item, version, track, edge, journal)
                if direct:
                    # Replacing with another file of *identical size* must
                    # invalidate the old range and ETag before sending a byte.
                    new_file = track.with_suffix(".replaced")
                    new_file.write_bytes(b"x"*track.stat().st_size)
                    new_file.replace(track)
                    browser.raw(url, headers={"If-None-Match":etag},status=410)
                    browser.raw(url, headers={"Range":"bytes=0-9"},status=410)
                    assert sql(f"SELECT state FROM media_version_snapshot_states WHERE version_id='{version}'") == "faulted"
                    assert sql("SELECT count(*) FROM version_snapshot_faults") == "0"
                log = (state / "nginx-access.jsonl").read_text()
                assert ticket not in log and password not in log and str(item) not in log and browser.cookies["Cookie"] not in log
                entries = [json.loads(line) for line in log.splitlines()]
                assert any(e["status"] == 304 and e["result"] == "success" for e in entries)
            finally:
                browser.http.close()
    print("HTTPS, authenticated media, validators, range handoff, journal rotation and download leases passed")


def abs_hls(client,sql,item,work,password):
    token=client.login("absreader",password,abs_client=True)
    play=f"/abs/api/items/{item}/play"
    opened=client.request(play,token,body=dict(supportedMimeTypes=["audio/flac"]))
    assert opened["playMethod"]==2 and opened["audioTracks"][0]["mimeType"]=="application/vnd.apple.mpegurl"
    path="/abs"+opened["audioTracks"][0]["contentUrl"]
    session="/abs/api/session/"+opened["id"]
    assert client.request(session,token)["audioTracks"]==opened["audioTracks"]
    assert path==f"/abs/hls/{opened['id']}/output.m3u8"
    client.raw(session+"/track/1",token,status=404)
    client.raw(path+"?token=bad",status=401)
    client.raw(path.replace(opened["id"],str(uuid.uuid4())),status=404)
    data,headers=client.raw(path)
    assert headers["Content-Type"]=="application/vnd.apple.mpegurl" and token.encode() not in data
    assert data==client.raw(path,token)[0] and data.endswith(b"#EXT-X-ENDLIST\n")
    chunks=[r for r in data.decode().splitlines() if r.endswith(".ts")]
    assert len(chunks)==3
    folder=work/"hls"
    folder.mkdir()
    (folder/"output.m3u8").write_bytes(data)
    url=path.removesuffix("output.m3u8")
    client.raw(url+"output-1.ts",status=404)
    for chunk in reversed(chunks):
        payload,headers=client.raw(url+chunk)
        assert headers["Content-Type"]=="video/mp2t" and payload[0]==0x47
        assert headers["Cache-Control"]=="private, no-store"
        assert client.raw(url+chunk,token,headers={"Range":"bytes=0-3"},status=206)[0]==payload[:4]
        (folder/chunk).write_bytes(payload)
    decoded=subprocess.run([FFMPEG,"-v","error","-xerror","-i",folder/"output.m3u8",
                                     "-map","0:a:0","-f","s16le","pipe:1"],check=True,capture_output=True)
    assert not decoded.stderr,decoded.stderr
    assert abs(len(decoded.stdout)/96000-opened["duration"])<0.012
    client.request(session+"/close",token,method="POST")
    client.raw(path,status=404)
    client.raw(url+chunks[0],status=404)
    forced=client.request(play,token,body=dict(forceTranscode=True))
    assert forced["playMethod"]==2
    new=url.replace(opened["id"],forced["id"])
    client.raw(new+chunks[0])
    assert sql("SELECT count(*) FROM scan_jobs WHERE mode='hls'")=="3"
    sql("UPDATE library_grants SET can_play=false WHERE user_id=(SELECT user_id FROM users WHERE username='absreader')")
    client.raw(new+chunks[0],status=404)
    client.request("/abs/logout",token,method="POST")
    sql("UPDATE library_grants SET can_play=true WHERE user_id=(SELECT user_id FROM users WHERE username='absreader')")
    print("ABS HLS automatic fallback, forced transcode, reverse seeks, cache, decoding and revocation passed")


def abs_media(client, sql, item, track, password, operator):
    """Use the ordinary HTTPS listener, without a client certificate or a web cookie."""
    base = "/abs"
    status = client.request(base + "/status")
    assert client.request(base) == client.request(base + "/") == status
    html, headers = client.raw(base, headers={"Accept": "text/html"})
    assert "连接听书 App" in html.decode() and headers["Cache-Control"] == "no-store"
    assert client.request(base + "/ping") == {"success": True}
    client.request(base + "/login", body=dict(username=operator, password=password), status=401)
    body, reply_headers = client.raw(base + "/login", body=dict(username="absreader", password=password),
                                     headers={"x-return-tokens": "true", "Accept-Encoding": "gzip"})
    assert not reply_headers.get("Content-Encoding")
    login = json.loads(body)["user"]
    token = login["accessToken"]
    assert token == login["token"] and token != login["refreshToken"]
    assert login["permissions"]["download"] is False
    abs_downloads(client, sql, item, track, token, password)
    assert client.request(base + "/api/authorize", token, method="POST")["user"]["token"] is None
    assert client.request(base + "/api/libraries", token)["libraries"]
    play = f"{base}/api/items/{item}/play"
    sql("UPDATE access_group_limits SET playback_limit=1")
    client.request(play,token,body=dict(forceTranscode="bad"),status=422)
    opened = client.request(play, token, body=dict(mediaPlayer="android", supportedMimeTypes=["audio/MP3"]))
    denied = client.request(play, token, body={}, status=429)
    assert denied["code"] == "QUOTA_EXCEEDED" and denied["details"]["reason"] == "active_playback"
    ticket, audio = opened["id"], opened["audioTracks"][-1]
    if len(opened["audioTracks"]) == 2:
        titles = ["0001 礼物","0002 黑色卡片"]
        assert [t["title"] for t in opened["audioTracks"]] == titles
        assert [t["title"] for t in opened["chapters"]] == titles
        detail = client.request(f"{base}/api/items/{item}?expanded=1",token)
        for source in (opened["libraryItem"],detail):
            assert [t["title"] for t in source["media"]["chapters"]]==titles
            for files in (source["libraryFiles"],source["media"]["audioFiles"],source["media"]["tracks"]):
                assert [f["metadata"]["filename"] for f in files]==[t+".mp3" for t in titles]
        assert sql("SELECT count(*) FROM media_chapters WHERE title='Chapter 1'")=="2"
    session = f"{base}/api/session/{ticket}"
    normal = base + audio["contentUrl"]
    direct = f"{base}/public/session/{ticket}/track/{audio['index']}"
    client.raw(normal, status=401)
    client.raw(session, status=401)
    client.raw(direct + "?token=bad", status=401)
    client.raw(direct.replace(ticket, str(uuid.uuid4())), status=404)
    internal = sql("SELECT session_id FROM playback_sessions WHERE media_channel='audiobookshelf' AND NOT closed")
    assert internal and internal != ticket
    client.raw(direct.replace(ticket, internal), status=404)
    sql(f"UPDATE playback_sessions SET active_until=now()-interval '1 second' WHERE session_id='{internal}'")
    client.raw(direct, status=404)
    sql(f"UPDATE playback_sessions SET active_until=now()+interval '2 hours' WHERE session_id='{internal}'")
    expected = track.read_bytes()
    inline = f"{base}/api/items/{item}/file/{opened['libraryItem']['media']['audioFiles'][-1]['ino']}"
    for path, auth in [(inline, token), (normal, token), (normal + "?token=" + token, None), (direct, None)]:
        data, headers = client.raw(path, auth, headers={"Range": "bytes=1-2"}, status=206)
        assert data == expected[1:3] and headers["Content-Range"] == f"bytes 1-2/{len(expected)}"
        assert headers["Cache-Control"] == "private, no-store"
        assert client.raw(path, auth, method="HEAD")[1]["Content-Length"] == str(len(expected))
    client.request(session + "/sync", token, body=dict(currentTime=.1, timeListened=.1))
    assert client.request(session, token)["currentTime"] == .1
    client.request(session + "/close", token, method="POST")
    client.raw(direct, status=404)
    client.raw(inline, token, status=403)
    history = client.request(base + "/api/me/item/listening-sessions/"+item, token)
    entry, = history["sessions"]
    assert entry["timeListening"]==.1 and entry["currentTime"]==.1 and entry["id"]!=ticket
    assert client.request(base + "/api/me/listening-stats",token)["totalTime"]==.1
    resume = client.request(play, token, body={})
    assert resume["id"] != ticket and resume["currentTime"] == .1
    renewed = direct.replace(ticket, resume["id"])
    client.raw(renewed)
    client.request(base + "/logout", token, method="POST")
    client.raw(renewed, status=404)
    client.request(base + "/api/me", token, status=401)
    sql("UPDATE access_group_limits SET playback_limit=4")
    token = client.login("absreader", password, abs_client=True)
    again = client.request(play, token, body={})
    active = direct.replace(ticket, again["id"])
    client.raw(active)
    sql("UPDATE library_grants SET can_play=false WHERE user_id=(SELECT user_id FROM users WHERE username='absreader')")
    client.raw(active, status=404)
    client.request(play, token, body={}, status=403)
    sql("UPDATE library_grants SET can_play=true WHERE user_id=(SELECT user_id FROM users WHERE username='absreader')")
    playing = client.request(play, token, body={})
    active = direct.replace(ticket, playing["id"])
    owner = client.login(operator, password)
    for enabled in (False, True):
        client.request("/api/v1/admin/plugins/audiobookshelf", owner, method="PUT", body=dict(enabled=enabled))
        for path in (base, base + "/", base + "/status", base + "/ping"):
            client.raw(path, status=200 if enabled else 404)
        client.raw(active, status=404)
    client.request(base + "/api/me", token, status=401)
    print("ABS on web HTTPS: URL, sign-in, ranges, Android, resume, grants, logout and plugin revocation passed")
    return ticket


def abs_downloads(client, sql, item, track, token, password):
    base = "/abs/api/"
    detail = client.request(f"{base}items/{item}?expanded=1", token)
    ino = detail["media"]["audioFiles"][-1]["ino"]
    path = f"{base}items/{item}/file/{ino}/download"
    client.raw(path, status=401)
    client.raw(path, token, status=403)
    reader = sql("SELECT user_id FROM users WHERE username='absreader'")
    library = detail["libraryId"]
    book = base+"items/"+item+"/download"
    library_zip = base+"libraries/"+library+"/download?ids="+item
    inline = path.removesuffix("/download")
    for url in (inline,book,library_zip):
        client.raw(url, status=401)
        client.raw(url, token, status=403)
    playlist = client.request(base+"playlists",token,body=dict(
        name="试听", libraryId=library, items=[dict(libraryItemId=item)]))
    assert playlist["items"][0]["libraryItem"] == detail
    expected = client.request(base+"playlists", token)
    for url in (base+"playlists",base+"libraries/"+library+"/playlists"):
        data, headers = client.raw(url,token,headers={"Accept-Encoding":"gzip"})
        assert headers.get("Content-Encoding")=="gzip" and headers["Content-Type"].startswith("application/json")
        assert json.loads(gzip.decompress(data)) == client.request(url,token)
    assert expected == {"playlists":[playlist]}
    client.raw(base+"playlists/"+playlist["id"],token,method="DELETE")
    sql(f"INSERT INTO library_downloaders(user_id,library_id) VALUES ('{reader}','{library}')")
    assert client.request(base + "me", token)["permissions"]["download"] is True
    assert client.request(base + "authorize", token, method="POST")["user"]["permissions"]["download"] is True
    version = sql(f"SELECT version_id FROM catalog_items WHERE item_id='{item}'")
    replacement = sql(f"""INSERT INTO media_versions(item_id,duration_ms,signature)
                         VALUES('{item}',1000,sha256('new edition')) RETURNING version_id""")
    sql(f"UPDATE catalog_items SET version_id='{replacement}' WHERE item_id='{item}'")
    client.raw(path,token,status=404)
    sql(f"UPDATE catalog_items SET version_id='{version}',hidden=true WHERE item_id='{item}'")
    client.raw(path,token,status=404)
    sql(f"UPDATE catalog_items SET hidden=false WHERE item_id='{item}'")
    client.raw(path.replace(item, str(uuid.uuid4())), token, status=404)
    client.raw(path.replace(ino, str(uuid.uuid4())), token, status=404)
    client.raw(path + "?token=" + token, "wrong", status=401)
    client.raw(path + "?token=" + token + "&token=" + token, status=401)
    content = track.read_bytes()
    _, headers = client.raw(path, token, method="HEAD")
    etag = headers["ETag"]
    assert headers["Content-Length"] == str(len(content)) and headers["Content-Type"] == "audio/mpeg"
    assert headers["Content-Disposition"].startswith("attachment")
    assert unquote(headers["Content-Disposition"].split("UTF-8''")[-1]) == detail["libraryFiles"][-1]["metadata"]["filename"]
    client.raw(path, token, headers={"If-None-Match": etag}, status=304)
    client.raw(path, token, headers={"Range": f"bytes={len(content)}-"}, status=416)
    assert sql("SELECT count(*) FROM active_account_downloads") == "0"
    sql(f"""UPDATE access_group_limits SET download_limit=1;
            UPDATE library_grants SET can_play=false WHERE user_id='{reader}';
            UPDATE media_formats SET content_type=NULL;""")
    client.request(f"{base}items/{item}/play",token,body={},status=403)
    data, headers = client.raw(path + "?token=" + token, headers={"Range": "bytes=1-2", "If-Range": etag}, status=206)
    assert data == content[1:3] and headers["Content-Range"] == f"bytes 1-2/{len(content)}"
    assert headers["Content-Type"] == "audio/mpeg"
    assert headers["Cache-Control"] == "private, no-store"
    assert headers["Content-Disposition"].startswith("attachment")
    assert unquote(headers["Content-Disposition"].split("UTF-8''")[-1]) == detail["libraryFiles"][-1]["metadata"]["filename"]
    assert headers.get("Content-Encoding") in (None, "identity")
    wait_for(lambda: sql("SELECT count(*) FROM download_transfers"), "0")
    assert sql("SELECT media_channel FROM download_leases") == "audiobookshelf"
    second = client.login("absreader", password, abs_client=True)
    assert client.request(path,second,status=429)["details"]["reason"]=="active_downloads"
    # HEAD does not consume a transfer or displace the other device.
    client.raw(path,second,method="HEAD")
    client.request("/abs/logout",second,method="POST")
    data, _ = client.raw(path, token)
    assert data == content
    wait_for(lambda: sql("SELECT count(*) FROM active_account_downloads"), "0")
    sql(f"""UPDATE access_group_limits SET download_limit=3;
            UPDATE library_grants SET can_play=true WHERE user_id='{reader}';
            UPDATE media_formats SET content_type='audio/mpeg';""")
    assert client.raw(inline,token)[0] == content
    wait_for(lambda: sql("SELECT count(*) FROM active_account_downloads"), "0")
    client.raw(library_zip.split("?")[0],token,status=400)
    client.raw(library_zip+","+str(uuid.uuid4()),token,status=404)
    client.raw(library_zip.replace(library,str(uuid.uuid4())),token,status=404)
    def archive(url, expected):
        _, headers = client.raw(url,token,method="HEAD")
        assert headers["Content-Type"]=="application/zip"
        assert sql("SELECT count(*) FROM active_account_downloads")=="0"
        data, result = client.raw(url,token,headers={"Accept-Encoding":"gzip"})
        assert int(headers["Content-Length"])==len(data) and not result.get("Content-Encoding")
        assert result["Content-Disposition"].startswith("attachment")
        with zipfile.ZipFile(io.BytesIO(data)) as files:
            assert files.testzip() is None
            assert {name:files.read(name) for name in files.namelist()}==expected
        wait_for(lambda: sql("SELECT count(*) FROM active_account_downloads"), "0")
    if len(detail["media"]["audioFiles"])==1:
        assert client.raw(book,token)[0] == content
        wait_for(lambda: sql("SELECT count(*) FROM active_account_downloads"), "0")
        archive(library_zip,{"001/"+detail["libraryFiles"][0]["metadata"]["filename"]:content})
    else:
        expected = {"0001 礼物.mp3":(1).to_bytes(4,"big"),"0002 黑色卡片.mp3":content}
        archive(book,expected)
        second,version2 = str(uuid.uuid4()),str(uuid.uuid4())
        sql(f"""
        INSERT INTO catalog_items(item_id,library_id,title,title_key,search_fields,metadata,availability,snapshot_only)
        SELECT '{second}',library_id,'../second','second',search_fields,metadata,availability,true
            FROM catalog_items WHERE item_id='{item}';
        INSERT INTO media_versions(item_id,version_id,duration_ms,signature)
            VALUES ('{second}','{version2}',60000,sha256(uuid_send('{version2}'::uuid)));
        UPDATE catalog_items SET version_id='{version2}' WHERE item_id='{second}';
        INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,label,stream_index,sha256,size_bytes)
            SELECT '{version2}',1,0,60000,'../secret',0,sha256,size_bytes FROM media_tracks
            WHERE version_id='{version}' AND ordinal=2;
        UPDATE access_group_limits SET download_limit=1;
        """)
        bulk = library_zip+","+second
        assert client.request(bulk,token,status=429)["details"]["reason"]=="active_downloads"
        assert sql("SELECT count(*) FROM active_account_downloads")=="0"
        sql("UPDATE access_group_limits SET download_limit=3")
        archive(bulk+","+item,{"001/"+k:v for k,v in expected.items()} | {"002/第1集.mp3":content})
        sql(f"UPDATE catalog_items SET hidden=true WHERE item_id='{second}'")
        client.raw(bulk,token,status=404)
    print("ABS single file, full book and multiple-book ZIP, integrity, grants, per-book quota and lease release passed")
    sql(f"DELETE FROM library_downloaders WHERE user_id='{reader}'")
    client.raw(path, token, headers={"If-None-Match": etag}, status=403)
    assert not client.request(base + "me", token)["permissions"]["download"]
    print("ABS download: grant, denial, attachment, HEAD, 304, 416, 206, bytes, lease and revocation passed")


def media(browser, sql, item, version, device, path):
    create = dict(device_id=device, item_id=item, preference="direct_only",
                  capabilities=dict(formats=[dict(container="mp3", codec="mp3")], hls=False))
    create_path = "/api/v1/playback/sessions"
    browser.raw(create_path, headers={"Origin": "https://example.invalid"}, body=create, status=403)
    session = browser.request(create_path, body=create, status=201)
    track = session["resources"][-1]
    url, etag, content = track["url"], track["etag"], path.read_bytes()
    if len(session["resources"])==2:
        detail = browser.request("/api/v1/items/"+item)
        for timeline in (session["timeline"],detail["timeline"]):
            assert [c["title"] for c in timeline["chapters"]]==["0001 礼物","0002 黑色卡片"]
    browser.raw(f"/_internal_media/tracks/{path.name}", status=404)
    browser.raw(url, headers={"Cookie": ""}, status=401)
    browser.raw(url, token="wrong-channel", status=403)
    data, headers = browser.raw(url, headers={"Sec-Fetch-Dest": "audio"})
    assert data == content and headers["ETag"] == etag
    assert headers["Accept-Ranges"] == "bytes" and headers["Content-Type"] == "audio/mpeg"
    assert headers["X-Content-Type-Options"] == "nosniff" and uuid.UUID(headers["X-Request-ID"])
    assert headers["Cache-Control"] == "private, no-store"
    assert "Content-Encoding" not in headers and "X-Accel-Redirect" not in headers
    length = len(content)
    for value, start, end in [("1-2", 1, 2), ("-2", length-2, length-1), ("3-", 3, length-1)]:
        data, headers = browser.raw(url, headers={"Range": "bytes=" + value, "If-Range": etag}, status=206)
        assert headers["Content-Range"] == f"bytes {start}-{end}/{length}"
        assert data == content[start:end+1] and headers["ETag"] == etag
    assert browser.raw(url, headers={"Range": "bytes=1-2", "If-Range": "W/" + etag})[0] == content
    data, headers = browser.raw(url, headers={"Range": f"bytes={length}-"}, status=416)
    assert headers["Content-Range"] == f"bytes */{length}" and json.loads(data)["request_id"] == headers["X-Request-ID"]
    data, headers = browser.raw(url, headers={"Range": "bytes=1-2"}, method="HEAD")
    assert data == b"" and headers["Content-Length"] == str(length)
    data, headers = browser.raw(url, headers={"If-None-Match": "W/" + etag}, status=304)
    assert not data and headers["ETag"] == etag and headers["Cache-Control"] == "private, no-store"
    sql("UPDATE library_grants SET can_play=false")
    browser.raw(url, headers={"If-None-Match": etag}, status=403)
    sql("UPDATE library_grants SET can_play=true")
    return url, etag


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
    for direct in (False, True):
        with tempfile.TemporaryDirectory(prefix="audnext-edge-") as directory:
            work = Path(directory)
            with cluster(work) as settings:
                check(work, *settings, direct=direct)
