"""Authenticated native and ABS sessions. No external server or media decoder required."""
import argparse
import hashlib
import json
from pathlib import Path
import secrets
import statistics
import tempfile
import time
import uuid

from backend_support import AppConnection, BIN, Client, cluster, run, server


def seed(work, sql, count):
    # Synthetic bytes are only used to check object identity, length and
    # handoff to the edge. The scanner suite exercises actual audio files.
    folder = work / "media" / "tracks"
    folder.mkdir(parents=True)
    for n in range(1, count + 1):
        content = n.to_bytes(4, "big")
        path = folder / (hashlib.sha256(content).hexdigest() + "-4")
        path.write_bytes(content)
    item, version, library = (str(uuid.uuid4()) for _ in range(3))
    sql(f"""
    UPDATE access_group_limits SET sync_batch=100,playback_limit=4;
    INSERT INTO libraries(library_id,name) VALUES ('{library}','Playback');
    INSERT INTO library_grants(library_id,user_id,can_read,can_play)
        SELECT '{library}',user_id,true,true FROM users;
    INSERT INTO library_downloaders(user_id,library_id) SELECT user_id,library_id FROM library_grants;
    INSERT INTO catalog_items(item_id,library_id,title,title_key,search_fields,metadata,availability,snapshot_only)
        VALUES ('{item}','{library}','Playback','playback','{{playback}}',
                '{{"fields":{{"title":"Playback"}},"sources":{{}}}}','available',true);
    INSERT INTO media_versions(item_id,version_id,duration_ms,signature)
        VALUES ('{item}','{version}',{count * 60000},sha256(uuid_send('{version}'::uuid)));
    UPDATE catalog_items SET version_id='{version}' WHERE item_id='{item}';
    INSERT INTO media_contents(sha256,size_bytes,snapshot_installed)
        SELECT sha256(int4send(n)),4,true FROM generate_series(1,{count}) n;
    INSERT INTO media_formats(sha256,size_bytes,stream_index,container,codec,content_type)
        SELECT sha256,size_bytes,0,'mp3','mp3','audio/mpeg' FROM media_contents;
    INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,label,stream_index,sha256,size_bytes)
        SELECT '{version}',n,(n-1)::bigint*60000,60000,'第'||n||'集',0,sha256(int4send(n)),4
        FROM generate_series(1,{count}) n;
    INSERT INTO media_chapters(version_id,title,start_ms,end_ms)
        SELECT version_id,label,offset_ms,offset_ms+duration_ms FROM media_tracks;
    UPDATE builtin_plugins SET enabled=true WHERE id='audiobookshelf';
    ANALYZE media_contents; ANALYZE media_tracks; ANALYZE media_formats; ANALYZE media_chapters;
    """)
    return item, version, path


def check(work, env, sql, tracks=8, runs=5, open_runs=0):
    password = secrets.token_urlsafe(24)
    run(BIN / "audiobook-api", "bootstrap-user", "listener", env=env, input=password)
    item, version, last_file = seed(work, sql, tracks)
    app = work / "app"
    app.mkdir(mode=0o700)
    env.update(AB_APP_SOCKET_DIR=str(app))
    with server(work, env) as public:
        private = Client(public.port)
        private.http = AppConnection(app / "app.sock")
        try:
            sessions(public, private, sql, password, item, version, tracks, runs, last_file, open_runs)
        finally:
            private.http.close()


def archive_manifest(media, sql, client, token, version, url, count):
    """A synthetic published archive. Real codec checks live in derived_media.py."""
    directory = media / "derived/objects"
    directory.mkdir(parents=True, exist_ok=True)
    job = str(uuid.uuid4())
    sql(f"""
        UPDATE media_formats SET content_type=NULL;
        INSERT INTO scan_jobs(job_id,library_id,version_id,kind,mode,generation_spec,state,generation,
                              started_at,ended_at,result_artifact_ids)
            SELECT '{job}',library_id,version_id,'prebuild','mp4','{{}}','succeeded',1,now(),now(),
                   ARRAY(SELECT md5(i::text)::uuid FROM generate_series(1,{count}) i)
            FROM catalog_items WHERE version_id='{version}';
        INSERT INTO scan_attempts(job_id,generation,ready_at,started_at,ended_at,outcome)
            VALUES('{job}',1,now(),now(),now(),'succeeded');
        INSERT INTO derived_outputs(job_id,cache_key) VALUES('{job}',sha256(uuid_send('{job}')));
        INSERT INTO derived_files(file_id,job_id,generation,kind,track_id,origin_ms,sha256,size_bytes)
            SELECT md5(ordinal::text)::uuid,'{job}',1,'artifacts',track_id,offset_ms,sha256,size_bytes
            FROM media_tracks WHERE version_id='{version}';
        ANALYZE derived_files;
    """)
    ids = sql(f"SELECT unnest(result_artifact_ids) FROM scan_jobs WHERE job_id='{job}'").splitlines()
    for i, key in enumerate(ids, 1):
        (directory / key).write_bytes(i.to_bytes(4, "big"))
    log = media.parent / "api.log"
    durations = []
    for _ in range(2):
        start = time.perf_counter()
        files = client.request(url, token)["files"]
        durations.append(round(1000 * (time.perf_counter() - start), 1))
        assert [f["resource_id"] for f in files] == ids
        assert log.read_text().count('"event":"derived_integrity_checked"') == count
    sql("UPDATE media_formats SET content_type='audio/mpeg'")
    print(f"Archive manifest {durations[0]} ms initial, {durations[1]} ms repeat, no duplicate hashes")


def sessions(public, private, sql, password, item, version, count, runs, last_file, open_runs):
    credentials = public.request("/api/v1/auth/login",
                                 body=dict(username="listener", password=password,
                                           transport="bearer", device_name="App"))
    token, device = credentials["access_token"], credentials["device"]["device_id"]
    last_ms = count * 60000
    create = dict(device_id=device, item_id=item, preference="direct_only",
                  capabilities=dict(formats=[dict(container="mp3", codec="mp3")], hls=False))
    path = "/api/v1/playback/sessions"
    public.request(path, token, body=create, status=403)
    # The public listener can reject the bearer request before consuming the
    # body and close this socket. The next request tests a separate route.
    public.http.close()
    if open_runs:
        # A fresh idempotency key and explicit close on each iteration ensure
        # that these are new sessions, not cached responses or quota failures.
        times = []
        seen = set()
        for _ in range(open_runs + 1):
            started = time.perf_counter()
            sample = private.request(path, token, body=create, status=201)
            times.append((time.perf_counter() - started) * 1000)
            session_id = sample["session"]["session_id"]
            assert session_id not in seen and len(sample["resources"]) == count
            seen.add(session_id)
            private.request(f"{path}/{session_id}/close", token, method="POST")
        print(f"Native creation median {statistics.median(times[1:]):.2f} ms over {open_runs} sessions")
    key = {"Idempotency-Key": str(uuid.uuid4())}
    started = time.perf_counter()
    opened = private.request(path, token, body=create, headers=key, status=201)
    print(f"{count} tracks, native create {(time.perf_counter() - started)*1000:.1f} ms", flush=True)
    assert private.request(path, token, body=create, headers=key, status=201) == opened
    session = opened["session"]
    layout = opened["timeline"]
    assert len(layout["tracks"]) == len(layout["chapters"]) == len(opened["resources"]) == count
    assert layout["duration_ms"] == last_ms
    track = opened["resources"][-1]
    public.request(track["url"], token, status=403)
    _, headers = private.raw(track["url"], token)
    assert headers["x-request-id"] in headers["x-accel-redirect"]
    private.raw(track["url"], token, headers={"If-None-Match": track["etag"]}, status=304)
    private.raw(track["url"], token, headers={"Range": "bytes=4-"}, status=416)
    download = f"/api/v1/items/{item}/media-versions/{version}/download"
    assert len(public.request(download, token)["files"]) == count

    def position(ms):
        index = min(ms // 60000, count - 1)
        return dict(media_version_id=version, track_id=layout["tracks"][index]["track_id"],
                    track_ms=ms - index * 60000, book_ms=ms)

    # A seek and a creation should not store a second timeline. A repair can
    # rotate current ETags without changing the historical idempotent reply.
    assert "layout_v1" not in opened
    receipt_size = int(sql("SELECT max(pg_column_size(response)) FROM catalog_receipts "
                           "WHERE operation='createPlaybackSession'"))
    assert receipt_size < 4096
    print(f"Native creation receipt {receipt_size} bytes", flush=True)
    if count <= 20:
        target = path + "/" + session["session_id"] + "/playback"
        target_key = {"Idempotency-Key": str(uuid.uuid4())}
        seek = dict(position=position(61000))
        condition = f" WHERE sha256=sha256(int4send({count}))"
        sql("UPDATE media_contents SET snapshot_cache_key=gen_random_uuid()" + condition)
        assert private.request(path, token, body=create, headers=key, status=201) == opened
        moved = private.request(target, token, body=seek, headers=target_key)
        assert moved["resources"][-1]["etag"] != track["etag"]
        assert private.request(target + "?target_id=" + moved["target_id"], token) == moved
        sql("UPDATE media_contents SET snapshot_recheck_required=true" + condition)
        assert private.request(target, token, body=seek, headers=target_key, status=409)["code"] == "MEDIA_UNAVAILABLE"
        sql("UPDATE media_contents SET snapshot_cache_key=NULL,snapshot_recheck_required=false" + condition)
        assert private.request(target, token, body=seek, headers=target_key) == moved
        # A previous release stored the complete object as JSONB.
        sql("UPDATE catalog_receipts SET response=:'old'::jsonb WHERE operation='targetPlaybackPosition'",
            "-v", "old=" + json.dumps(moved))
        assert private.request(target, token, body=seek, headers=target_key) == moved

    bookmarks = f"/api/v1/items/{item}/bookmarks"
    for pos in [position(0), position(59999), position(60000), position(last_ms)]:
        public.request(bookmarks, token, body=dict(note="Boundary", position=pos), status=201)
    first = public.request(bookmarks + "?include_total=true&limit=2", token)
    assert first["total_pages"] == 2 and first["current_page"] == 1
    last = public.request(bookmarks + "?include_total=true&limit=2&cursor=" + first["next_cursor"], token)
    assert last["total_pages"] == 2 and last["current_page"] == 2 and last["next_cursor"] is None
    invalid = [dict(position(0), book_ms=60000, track_ms=60000),
               dict(position(0), book_ms=-1, track_ms=-1),
               dict(position(0), book_ms=2**63 - 1, track_ms=2**63 - 1),
               dict(position(60000), track_ms=1),
               dict(position(60000), media_version_id=str(uuid.uuid4())),
               dict(position(last_ms), track_id=str(uuid.uuid4())), position(last_ms + 1)]
    for pos in invalid:
        error = public.request(bookmarks, token, body=dict(note="Bad", position=pos), status=422)
        assert error["code"] == "INVALID_POSITION"

    def event(sequence, pos):
        return dict(event_id=str(uuid.uuid4()), session_id=session["session_id"], device_id=device,
                    sequence=sequence, item_id=item, media_version_id=version, position=pos,
                    action="seek", client_at=None)

    def batch(base, events):
        return dict(batch_id=str(uuid.uuid4()), branch_id=session["branch_id"],
                    base_revision=base, events=events)

    sync = "/api/v1/sync/batches"
    for pos in invalid:
        body = batch(0, [event(1, position(59999)), event(2, pos)])
        assert public.request(sync, token, body=body, status=422)["code"] == "INVALID_POSITION"
    assert sql("SELECT count(*) FROM playback_events") == "0"
    body = batch(0, [event(1, position(59999)), dict(event(2, position(60000)), action="listen",
                     interval_start=position(59999), listened_ms=1), event(3, position(last_ms))])
    response = public.request(sync, token, body=body)
    assert response["outcome"] == "applied" and response["position"] == position(last_ms)
    assert public.request(sync, token, body=body) == response
    assert public.request(sync + "/" + body["batch_id"], token) == response
    assert public.request(sync, token, body=dict(body, events=body["events"][:1]),
                          status=409)["code"] == "BATCH_KEY_REUSED"
    costs = []
    for i in range(runs + 1):
        body = batch(i + 1, [event(i + 4, position(last_ms - i - 1))])
        started = time.perf_counter()
        reply = public.request(sync, token, body=body)
        costs.append((time.perf_counter() - started) * 1000)
        assert reply["next_base_revision"] == i + 2
    print(f"Native sync median {statistics.median(costs[1:]):.2f} ms", flush=True)
    events = [event(i + runs + 5, position((i * 60000) % last_ms)) for i in range(100)]
    assert public.request(sync, token, body=batch(runs + 2, events))["outcome"] == "applied"
    # The current edition now has the first two tracks in the opposite
    # order. A confirmed old position must move by the exact offset delta.
    replacement = str(uuid.uuid4())
    sql(f"""
        INSERT INTO media_versions(item_id,version_id,duration_ms,signature)
            VALUES ('{item}','{replacement}',120000,sha256(uuid_send('{replacement}'::uuid)));
        INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,stream_index,sha256,size_bytes)
            SELECT '{replacement}',3-ordinal,(2-ordinal)*60000,duration_ms,stream_index,sha256,size_bytes
            FROM media_tracks WHERE version_id='{version}' AND ordinal<=2;
        UPDATE catalog_items SET version_id='{replacement}' WHERE item_id='{item}';
    """)
    assert private.request(path, token, body=create, headers=key, status=201) == opened
    mapped = public.request(sync, token, body=batch(runs + 3, [event(runs + 105, position(413))]))
    track_id = sql(f"SELECT track_id FROM media_tracks WHERE version_id='{replacement}' AND ordinal=2")
    assert mapped["outcome"] == "applied"
    assert mapped["position"] == dict(media_version_id=replacement, track_id=track_id,
                                      track_ms=413, book_ms=60413)
    # Repeated audio in the candidate version is ambiguous.
    repeated = str(uuid.uuid4())
    sql(f"""
        INSERT INTO media_versions(item_id,version_id,duration_ms,signature)
            VALUES ('{item}','{repeated}',120000,sha256(uuid_send('{repeated}'::uuid)));
        INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,stream_index,sha256,size_bytes)
            SELECT '{repeated}',n,(n-1)*60000,duration_ms,stream_index,sha256,size_bytes
            FROM media_tracks CROSS JOIN generate_series(1,2) n
            WHERE version_id='{version}' AND ordinal=1;
        UPDATE catalog_items SET version_id='{repeated}' WHERE item_id='{item}';
    """)
    conflict = public.request(sync, token, body=batch(runs + 4, [event(runs + 106, position(414))]))
    assert conflict["outcome"] == "conflict_pending" and conflict["position"] == mapped["position"]
    sql(f"UPDATE catalog_items SET version_id='{version}' WHERE item_id='{item}'")
    current = path + "/" + session["session_id"]
    renew_key = {"Idempotency-Key": str(uuid.uuid4())}
    renewed = private.request(current + "/renew", token, method="POST", headers=renew_key)
    assert private.request(current + "/renew", token, method="POST", headers=renew_key) == renewed
    closed = private.request(current + "/close", token, method="POST")
    assert closed["state"] == "closed" and closed == private.request(current, token)
    if count <= 20:
        private.request(path + "/cancel-creation", token, body=create, headers=key, status=204)
        private.request(path + "/cancel-creation", token, body=create, headers=key, status=204)
        assert private.request(path, token, body=create, headers=key, status=409)["code"] == "SESSION_CLOSED"

    for base in ("/abs", "/abs/"):
        assert public.request(base) == public.request("/abs/status")
        html, headers = public.raw(base, headers={"Accept": "text/html,application/xhtml+xml"})
        assert "复制服务器地址" in html.decode() and "nonce-" in headers["Content-Security-Policy"]
    abs_token = public.login("listener", password, abs_client=True)
    play = f"/abs/api/items/{item}/play"
    public.request(play, method="POST", status=401)
    public.request(play, token, method="POST", status=401)
    abs_session = public.request(play, abs_token, body=dict(forceDirectPlay=True, mediaPlayer="android"))
    assert len(abs_session["audioTracks"]) == count
    path = "/abs/api/session/" + abs_session["id"]
    track_path = path + "/track/1"
    direct = track_path.replace("/abs/api/", "/abs/public/")
    public.raw(track_path, status=401)
    public.raw(track_path, abs_token)
    public.raw(track_path + "?token=" + abs_token)
    public.raw(direct, token, status=401)
    public.raw(direct + "?token=invalid", status=401)
    public.raw(direct, method="HEAD")
    _, headers = public.raw(direct, headers={"Range": "bytes=0-1"})
    assert "slice=0-1" in headers["x-accel-redirect"]
    public.raw(direct.replace(abs_session["id"], session["session_id"]), status=404)
    assert public.request(path, abs_token)["id"] == abs_session["id"]
    if count <= 20:
        detail_url = f"/abs/api/items/{item}?expanded=1"
        detail = public.request(detail_url, abs_token)
        assert abs_session["libraryItem"] == detail and private.request(path, abs_token)["libraryItem"] == detail
        files = detail["media"]["audioFiles"]
        assert files == detail["media"]["tracks"] and len(detail["libraryFiles"]) == count
        assert detail["media"]["ebookFile"] is None
        for n, (file, track, chapter) in enumerate(zip(files, abs_session["audioTracks"], abs_session["chapters"])):
            assert file["index"] == track["index"] == n + 1 and file["ino"] == layout["tracks"][n]["track_id"]
            assert file["title"] == track["title"] == f"第{n+1}集" and not track["isLocal"]
            assert file["duration"] == track["duration"] == 60 and file["startOffset"] == 60 * n
            assert file["metadata"] == dict(size=4, filename=f"第{n+1}集.mp3", ext=".mp3", path="", relPath="")
            library_file = detail["libraryFiles"][n]
            assert library_file["fileType"] == "audio" and library_file["ino"] == file["ino"]
            assert library_file["metadata"] == file["metadata"] and file["mimeType"] == "audio/mpeg"
            assert track["mimeType"] == "audio/mpeg" and track["metadata"] is None
            assert chapter == dict(detail["media"]["chapters"][n], id=n + 1)
            assert detail["media"]["chapters"][n]["id"] == n
        # A session keeps its selected timeline. Its nested library card
        # continues to represent the *current* edition until playback stops.
        sql(f"UPDATE catalog_items SET version_id='{replacement}' WHERE item_id='{item}'")
        previous = private.request(path, abs_token)
        assert previous["audioTracks"] == abs_session["audioTracks"]
        assert previous["libraryItem"] == public.request(detail_url, abs_token)
        assert len(previous["libraryItem"]["media"]["audioFiles"]) == 2
        sql(f"UPDATE catalog_items SET version_id='{version}' WHERE item_id='{item}'")
    costs = []
    for i in range(runs + 1):
        started = time.perf_counter()
        public.request(path + "/sync", abs_token, body=dict(currentTime=60 + i, timeListened=1))
        costs.append((time.perf_counter() - started) * 1000)
    print(f"ABS sync median {statistics.median(costs[1:]):.2f} ms", flush=True)
    private.request(path + "/sync", abs_token, body=dict(currentTime=last_ms / 1000 + 1.1), status=422)
    public.request(path + "/close", abs_token, body=dict(currentTime=last_ms / 1000 + .5))
    public.raw(direct, status=404)
    public.request(track_path, abs_token, status=409)
    assert public.request(f"/api/v1/items/{item}/progress", token)["position"] == position(last_ms)
    assert public.request(f"/api/v1/items/{item}/completion", token)["completed"]
    archive_manifest(last_file.parents[1], sql, public, token, version, download, count)
    sql("DELETE FROM library_downloaders")
    public.request(download, token, status=403)
    last_file.unlink()
    assert private.request(play, abs_token, body={}, status=409)["code"] == "MEDIA_UNAVAILABLE"
    assert sql("SELECT count(*) FROM version_snapshot_faults") == "1"
    assert public.request("/api/v1/items/" + item, token)["status_reason"] == "playback_unavailable"
    print("Playback, bookmarks, boundaries, batch atomicity, replay, permissions and media faults passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tracks", type=int, default=8)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--open-runs", type=int, default=0, help="also measure independent session creations")
    args = parser.parse_args()
    if args.tracks < 2 or not 1 <= args.runs < 60 or not 0 <= args.open_runs < 60:
        parser.error("Use at least 2 tracks, 1–59 sync runs and 0–59 additional session creations")
    with tempfile.TemporaryDirectory(prefix="audnext-playback-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings, **vars(args))
