"""Shared author/narrator avatars in a disposable PostgreSQL cluster. No external fetches."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
from pathlib import Path
import secrets
import tempfile
import uuid

from backend_support import BIN, FFMPEG, cluster, run, server
from catalog import seed


def check(work, env, sql):
    password = secrets.token_urlsafe(24)
    run(BIN / "audiobook-api", "bootstrap-user", "trial", "--operator", env=env, input=password)
    run(BIN / "audiobook-api", "bootstrap-user", "reader", env=env, input=password)
    seed(sql, 18, 1)
    # Same printed name, two different roles. One work in the authorized library.
    sql("""
        UPDATE named_entities SET name='同名' WHERE name IN ('作家3','演播3');
        INSERT INTO library_grants(library_id,user_id,can_read,can_manage)
        SELECT md5('library0')::uuid,user_id,true,true FROM users WHERE username='reader';
    """)
    restricted = sql("SELECT entity_id FROM named_entities WHERE name='作家2'")
    original = work / "sample.jpg"
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "color=size=256x256:color=teal",
        "-frames:v", "1", "-threads", "1", original)
    image = original.read_bytes() + b"trailing-private-data"
    with server(work, env) as client:
        admin = client.login("trial", password)
        reader = client.login("reader", password)
        base = "/api/v1/discovery/avatars/"

        def rows(kind, token=admin, extra=""):
            return client.request("/api/v1/discovery/entities?kind=" + kind + extra, token)["items"]

        def person(kind, token=admin, extra=""):
            row, = rows(kind, token, "&q=同名" + extra)
            return row

        author = person("authors")["entity_id"]
        narrator = person("narrators")["entity_id"]
        series = rows("series")[0]["entity_id"]
        assert author != narrator
        assert not person("authors", reader).get("avatar")

        plugins = "/api/v1/admin/plugins"
        toggle = plugins + "/avatar-search"
        def lookup(entity, query, source="ximalaya", token=admin, status=422, **extra):
            return client.request("/api/v1/admin/entities/" + entity + "/avatar/search", token,
                                  body=dict(source=source, query=query, **extra), status=status)

        def switches():
            return {item["id"]: item["enabled"] for item in client.request(plugins, admin)["items"]}

        original_switches = switches()
        assert not original_switches["avatar-search"]
        assert original_switches["audiobookshelf"]
        assert lookup(author, "no outbound call", status=409)["code"] == "AVATAR_SEARCH_DISABLED"
        client.request(toggle, reader, method="PUT", body={"enabled": True}, status=403)
        client.request(toggle, admin, method="PUT", body={"enabled": True, "extra": 1}, status=422)
        assert switches() == original_switches
        assert client.request(toggle, admin, method="PUT", body={"enabled": True}) == {
            "id": "avatar-search", "enabled": True}
        assert switches()["avatar-search"]
        lookup(author, "", token=reader, status=403)
        lookup(narrator, "", token=None, status=401)
        for entity in (restricted, series, str(uuid.uuid4())):
            lookup(entity, "", status=404)
        for source in ("ximalaya", "lanren", "zongheng", "fanqie", "wikipedia", "openlibrary",
                       "baike", "bangumi", "tadu", "yuewen", "17k", "qidian", "heiyan", "kujiang", "qimao"):
            assert lookup(author, "https://private.invalid/?q=hidden", source)["code"] == "INVALID_AVATAR_QUERY"
        preview = "/api/v1/admin/entities/" + author + "/avatar/previews/" + str(uuid.uuid4())
        client.request(preview, status=401)
        client.request(preview, reader, status=403)
        client.request(preview, admin, status=404)
        client.request(preview.replace(author, restricted), admin, status=404)
        lookup(author, "https://bgm.tv/subject/1", "bangumi")
        lookup(author, "https://www.baike.com/user/1", "baike")
        lookup(author, "https://www.tadu.com/book/1/2", "tadu")
        lookup(author, "a", "fake")
        lookup(author, "no outbound call", extra=True)
        lookup(narrator, "0")
        lookup(narrator, "https://www.ximalaya.com/sound/23")
        lookup(narrator, "no outbound call", page=0)
        client.request(toggle, admin, method="PUT", body={"enabled": False})
        assert switches() == original_switches
        client.request(preview, admin, status=409)
        assert lookup(narrator, "no outbound call", status=409)["code"] == "AVATAR_SEARCH_DISABLED"
        assert sql("SELECT count(*) FROM account_events WHERE action='plugin_changed' "
                   "AND details->>'plugin'='avatar-search'") == "2"
        events = sql("SELECT details FROM account_events")
        assert "no outbound call" not in events and "private.invalid" not in events
        assert sql("SELECT count(*) FROM entity_avatars") == "0"
        print("✓ Opt-in lookup, grant checks, strict input, independent plugins and no search history.")

        def change(entity, body, revision="default", token=admin, status=200, mime=None):
            headers = {"Origin": "https://localhost"}
            if revision is not None:
                headers["If-Match"] = '"' + revision + '"'
            if token:
                headers["Authorization"] = "Bearer " + token
            if isinstance(body, bytes):
                headers["Content-Type"] = mime or "image/jpeg"
            elif body is not None:
                headers["Content-Type"] = mime or "application/json"
                body = json.dumps(body).encode()
            connection = http.client.HTTPConnection("127.0.0.1", client.port, timeout=8)
            try:
                connection.request("DELETE" if body is None else "PUT",
                                   "/api/v1/admin/entities/" + entity + "/avatar", body, headers)
                with connection.getresponse() as response:
                    data = response.read()
                    result = json.loads(data) if data else {}
                    if status is None:
                        return response.status, result
                    assert response.status == status, (status, response.status, result)
                    return result
            finally:
                connection.close()

        link = {"url": "https://portraits.invalid/a%20b.jpg?token=opaque&size=320"}
        change(author, image, token=None, status=401)
        change(author, image, token=reader, status=403)
        change(author, link, token=reader, status=403)
        change(author, None, token=reader, status=403)
        change(author, link, revision=None, status=400)
        change(author, link, revision="bad", status=400)
        for entity in (restricted, series, str(uuid.uuid4())):
            change(entity, link, status=404)
        for url in ["", "a/b", "file:///a.jpg", "javascript:alert(1)", "data:image/png;base64,eA==",
                    "http://example.com/photo", "https://user:pw@example.com", "https:///bad",
                    "https://a\\b/image", "https://a\nb/image", "https://"]:
            assert change(author, dict(url=url), status=422)["code"] == "INVALID_AVATAR_URL"
        change(author, dict(link, extra=True), status=422)
        change(author, image, mime="image/png", status=415)
        change(author, b"bad", status=422)
        change(author, b"!" * 131073, status=413)
        assert sql("SELECT count(*) FROM entity_avatars") == "0"
        print("✓ Only site administrators can change visible people. Invalid links and images rejected.")

        with ThreadPoolExecutor(2) as pool:
            results = sorted(pool.map(lambda _: change(author, image, status=None), range(2)))
        assert [code for code, _ in results] == [200, 409]
        saved = results[0][1]
        assert saved["url"] is None and results[1][1]["code"] == "AVATAR_CHANGED"
        assert person("authors", reader, "&availability=available")["avatar"] == saved
        assert not person("narrators", reader).get("avatar")
        path = base + saved["avatar_id"]
        client.raw(path, status=401)
        data, headers = client.raw(path, reader)
        assert data.startswith(b"\xff\xd8") and b"trailing-private-data" not in data
        assert headers["Content-Type"] == "image/jpeg" and headers["Cache-Control"] == "no-store"
        assert headers["X-Content-Type-Options"] == "nosniff"
        assert sql("SELECT count(*) FROM account_avatars") == "0"
        uid = sql("SELECT user_id FROM users WHERE username='reader'")
        sql(f"DELETE FROM library_grants WHERE user_id='{uid}'")
        client.raw(path, reader, status=404)
        assert not rows("authors", reader)
        sql("UPDATE catalog_items SET hidden=true WHERE item_id=md5('item3')::uuid")
        client.raw(path, admin, status=404)
        change(author, None, saved["avatar_id"], status=404)
        sql("UPDATE catalog_items SET hidden=false WHERE item_id=md5('item3')::uuid")
        assert person("authors")["avatar"] == saved
        print("✓ Concurrent saves, re-encoding, restricted images, revoked grants and hidden titles.")

        direct = change(narrator, link)
        assert direct["url"] == link["url"]
        assert person("narrators")["avatar"] == direct
        assert person("authors")["avatar"] == saved
        client.raw(base + direct["avatar_id"], admin, status=404)
        change(author, None, direct["avatar_id"], status=409)
        replacement = change(author, link, saved["avatar_id"])
        assert replacement["avatar_id"] != saved["avatar_id"]
        client.raw(path, admin, status=404)
        assert sql("SELECT count(*) FROM entity_avatars WHERE jpeg IS NULL") == "2"
        restored = change(narrator, image, direct["avatar_id"])
        assert restored["url"] is None
        assert person("narrators")["avatar"] == restored
        change(narrator, None, restored["avatar_id"], status=204)
        change(author, None, replacement["avatar_id"], status=204)
        client.raw(base + restored["avatar_id"], admin, status=404)
        assert not person("authors").get("avatar") and not person("narrators").get("avatar")
        assert sql("SELECT count(*) FROM entity_avatars") == "0"
        assert sql("SELECT count(*) FROM account_events WHERE action LIKE 'entity_avatar_%'") == "6"
        assert "opaque" not in sql("SELECT details FROM account_events")
        print("✓ Same-name roles, link/upload replacement, stale URL invalidation, reset and private audit.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-portraits-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings)
