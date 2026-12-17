"""Generate and validate real HLS windows and MP4 artifacts on a private app socket."""
import json
from pathlib import Path
import re
import secrets
import sys
import tempfile
import time
import uuid

from backend_support import AppConnection, BIN, Client, FFMPEG, FFPROBE, cluster, process, run, server, wait_for


def check(work, env, sql):
    api = BIN / "audiobook-api"
    root, app = work / "library", work / "app"
    app.mkdir(mode=0o700)
    for folder in (root / "Example", work / "media/tracks", work / "media/covers"):
        folder.mkdir(parents=True)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    for i in range(1, 4):
        # Track 2 has exactly two windows of audio plus MP3 encoder padding.
        duration = 8 if i == 2 else 7
        run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", f"sine=frequency={220*i}:duration={duration}",
            "-c:a", "libmp3lame", root / "Example" / f"{i}.mp3")
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=password)
    library = run(api, "add-library", "operator", "Test", root, env=env).splitlines()[-1]
    sql(f"INSERT INTO scan_jobs(library_id,mode) VALUES('{library}','full')")
    gate, entered, encoder = work / "hold", work / "entered", work / "ffmpeg"
    encoder.write_text(f"""#!{sys.executable}
import os, sys, time
from pathlib import Path
gate = Path({str(gate)!r})
if gate.exists():
    Path({str(entered)!r}).touch()
    while gate.exists():
        time.sleep(.05)
os.execv({FFMPEG!r}, [{FFMPEG!r}, *sys.argv[1:]])
""")
    encoder.chmod(0o700)
    env.update(AB_TRANSCODE_LEASE_MS="2000", AB_TRANSCODE_RETRY_MS="100", AB_WORKER_BACKOFF_MAX_MS="200",
               AB_PUBLIC_ORIGIN="https://localhost", AB_APP_SOCKET_DIR=str(app),
               AB_WORKER_LISTEN="127.0.0.1:0", AB_WORKER_PROBE_MS="100", AB_SCAN_STABLE_MS="0",
               AB_SCAN_RECONCILE_SECONDS="0", AB_TRANSCODE_WINDOW_SECONDS="4",
               AB_MEDIA_DIR=str(work / "media"), AB_FFMPEG=str(encoder), AB_FFPROBE=FFPROBE)

    def await_job(condition):
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            state = sql(f"SELECT state||':'||coalesce(error_code,'') FROM scan_jobs WHERE {condition}")
            if state == "succeeded:":
                return
            assert not state.startswith(("failed:", "cancelled:")), (condition, state)
            time.sleep(.1)
        raise TimeoutError((condition, state))

    with process(BIN / "audiobook-worker", env, work / "worker.log"), server(work, env) as c:
        await_job("kind='scan'")
        credentials = c.request("/api/v1/auth/login", body=dict(username="operator", password=password,
                                transport="bearer", device_name="App"))
        token = credentials["access_token"]
        device = credentials["device"]["device_id"]
        item = sql("SELECT item_id FROM catalog_items")
        detail = c.request("/api/v1/items/" + item, token)
        version = detail["media_version_id"]
        tracks = detail["timeline"]["tracks"]
        assert len(tracks) == 3
        private = Client(c.port)
        private.http = AppConnection(app / "app.sock")
        session_path = "/api/v1/playback/sessions"

        def create(hls, *, mp4=False, key=None):
            formats = [dict(container="mp4", codec="aac")] if mp4 else []
            return private.request(session_path, token, headers=key, body=dict(device_id=device, item_id=item,
                                   preference="auto", capabilities=dict(formats=formats, hls=hls)), status=201)

        def ready(reply):
            await_job(f"job_id='{reply['job_id']}'")
            current = private.request(session_path + "/" + reply["session"]["session_id"] +
                                      "/playback?target_id=" + reply["target_id"], token)
            assert current["state"] == "ready" and current["mode"] == "transcode"
            return current["resources"]

        def media(url):
            c.raw(url, token, status=403)
            _, h = private.raw(url, token)
            name = h["x-accel-redirect"].split("?", 1)[0].split("/")[-1]
            return work / "media/derived/objects" / str(uuid.UUID(name))

        try:
            sql("UPDATE operations_queue SET paused=true")
            creation_key = {"Idempotency-Key": str(uuid.uuid4())}
            playback = create(True, mp4=True, key=creation_key)
            job = playback["job_id"]
            first = ready(playback)
            assert create(True, mp4=True, key=creation_key) == playback
            assert "layout_v1" not in playback
            assert len(first) == 1 and first[0]["kind"] == "manifests"
            assert first[0]["window_end_ms"] == 4000
            manifest = media(first[0]["url"]).read_text()
            assert manifest.startswith("#EXTM3U") and manifest.endswith("#EXT-X-ENDLIST\n")
            segments = re.findall(r"/api/v1/media/[\w-]+/segments/[\w-]+", manifest)
            assert len(segments) >= 3
            assert all(media(segment).stat().st_size > 0 for segment in segments)
            assert sql(f"SELECT jsonb_array_length(generation_spec->'tracks') "
                       f"FROM scan_jobs WHERE job_id='{job}'") == "1"
            job_status = c.request("/api/v1/jobs/" + job, token)
            assert job_status["job_id"] == job and "generation_spec" not in job_status
            page = c.request("/api/v1/jobs?type=on_demand", token)
            assert page["items"] == [job_status]
            prebuild = dict(type="prebuild", item_id=item, media_version_id=version)
            reuse = c.request("/api/v1/jobs", token, body=dict(prebuild, profile="aac-hls"), status=202)
            assert reuse["job_id"] == job
            track = tracks[1]
            pos = dict(media_version_id=version, track_id=track["track_id"], track_ms=4500,
                       book_ms=track["offset_ms"] + 4500)
            session = session_path + "/" + playback["session"]["session_id"]
            target_key = {"Idempotency-Key": str(uuid.uuid4())}
            target = private.request(session + "/playback", token, body=dict(position=pos), headers=target_key)
            assert target["job_id"] != job
            next_window = ready(target)
            assert private.request(session + "/playback", token, body=dict(position=pos), headers=target_key) == target
            assert next_window[0]["time_origin_ms"] == track["offset_ms"] + 4000
            assert 8000 < track["duration_ms"] <= 8120
            assert next_window[0]["window_end_ms"] == track["offset_ms"] + track["duration_ms"]
            # Seeking into the reported padding must resolve to the same
            # decodable window, never an empty third transcode.
            tail = dict(pos, track_ms=8000, book_ms=track["offset_ms"] + 8000)
            last = private.request(session + "/playback", token, body=dict(position=tail),
                                   headers={"Idempotency-Key": str(uuid.uuid4())})
            assert last["job_id"] == target["job_id"]
            assert ready(last)[0]["time_origin_ms"] == track["offset_ms"] + 4000
            private.raw(first[0]["url"], token, status=410)
            private.request(session + "/close", token, method="POST")
            private.raw(next_window[0]["url"], token, status=410)

            mp4 = dict(prebuild, profile="aac-mp4")
            build = c.request("/api/v1/jobs", token, body=mp4, status=202)
            assert build["state"] == "queued"
            sql("UPDATE operations_queue SET paused=false")
            await_job(f"job_id='{build['job_id']}'")
            assert sql(f"SELECT jsonb_array_length(generation_spec->'tracks') "
                       f"FROM scan_jobs WHERE job_id='{build['job_id']}'") == "3"
            # A pre-upgrade HLS job has the full source list. Its retry and
            # publication must remain valid after switching to compact windows.
            legacy = str(uuid.uuid4())
            sql(f"""
                WITH queued AS (
                    INSERT INTO scan_jobs(job_id,library_id,version_id,kind,mode,generation_spec,requested_by)
                    SELECT '{legacy}',h.library_id,h.version_id,'prebuild','hls',
                      jsonb_set(jsonb_set(h.generation_spec,'{{policy}}','1'),
                                '{{tracks}}',m.generation_spec->'tracks'),h.requested_by
                    FROM scan_jobs h CROSS JOIN scan_jobs m
                    WHERE h.job_id='{job}' AND m.job_id='{build['job_id']}' RETURNING job_id
                )
                INSERT INTO derived_outputs(job_id,cache_key) SELECT job_id,sha256(uuid_send(job_id)) FROM queued;
            """)
            await_job(f"job_id='{legacy}'")
            archive_key = {"Idempotency-Key": str(uuid.uuid4())}
            playback = create(True, mp4=True, key=archive_key)
            assert playback["job_id"] == build["job_id"]
            assert create(True, mp4=True, key=archive_key) == playback
            files = ready(playback)
            assert [r["track_id"] for r in files] == [t["track_id"] for t in tracks]
            for resource in files:
                assert resource["kind"] == "artifacts"
                path = media(resource["url"])
                assert path.stat().st_size == resource["length_bytes"]
                data = run(FFPROBE, "-v", "error", "-select_streams", "a:0", "-show_entries",
                           "stream=codec_name", "-of", "json", path)
                assert json.loads(data)["streams"][0]["codec_name"] == "aac"
                private.raw(resource["url"], token, headers={"If-None-Match": resource["etag"]}, status=304)
            # Force the archive download path, as for a source without a
            # directly downloadable MIME type. Keep the published formats.
            sql("""INSERT INTO library_downloaders(user_id,library_id)
                       SELECT user_id,library_id FROM library_grants ON CONFLICT DO NOTHING;
                   UPDATE media_formats SET content_type=NULL;""")
            download = f"/api/v1/items/{item}/media-versions/{version}/download"
            for _ in range(2):
                archive = c.request(download, token)["files"]
                assert [f["resource_id"] for f in archive] == [r["resource_id"] for r in files]
                assert [f["etag"] for f in archive] == [r["etag"] for r in files]
                assert all(f["content_type"] == "audio/mp4" for f in archive)
            # Even a same-length replacement must invalidate a memoized result.
            path = media(files[0]["url"])
            data = bytearray(path.read_bytes())
            data[-1] ^= 1
            changed = path.with_suffix(".changed")
            changed.write_bytes(data)
            changed.replace(path)
            c.request(download, token, status=410)
            private.raw(files[0]["url"], token, status=410)
            assert sql(f"SELECT detached FROM derived_outputs WHERE job_id='{build['job_id']}'") == "t"
            media(files[1]["url"]).unlink()
            private.raw(files[1]["url"], token, status=410)
            media(files[2]["url"])
            c.request(download, token, status=410)
            # Let the encoder own a slot, then change the volume marker.
            # It must not renew, publish, settle or reap against the other volume.
            marker = work / "media/tracks/.probe-slots/id"
            original = marker.read_text()
            gate.touch()
            try:
                rebuilt = c.request("/api/v1/jobs", token, body=mp4, status=202)
                retry = rebuilt["job_id"]
                assert retry != build["job_id"]
                for generation in (1, 2):
                    wait_for(entered.exists, True)
                    entered.unlink()
                    if generation == 1:
                        marker.write_text(str(uuid.uuid4()))
                    else:
                        # The second attempt still sees the right filesystem,
                        # but its original database binding has gone away.
                        sql("UPDATE scan_limits SET storage_id=gen_random_uuid()")
                    wait_for(lambda: sql("SELECT count(*) FROM scan_workers"), "0", timeout=4)
                    wait_for(lambda: sql(f"SELECT state,generation,lease_until<=now() FROM scan_jobs "
                                         f"WHERE job_id='{retry}'"), f"running|{generation}|t", timeout=5)
                    assert sql(f"SELECT count(*) FROM derived_files WHERE job_id='{retry}'") == "0"
                    if generation == 1:
                        marker.write_text(original)
            finally:
                gate.unlink()
                marker.write_text(original)
                sql(f"UPDATE scan_limits SET storage_id='{uuid.UUID(original)}'")
            await_job(f"job_id='{retry}'")
            assert sql(f"SELECT string_agg(outcome,',' ORDER BY generation) FROM scan_attempts "
                       f"WHERE job_id='{retry}'") == "expired,expired,succeeded"
            assert sql(f"SELECT DISTINCT generation FROM derived_files WHERE job_id='{retry}'") == "3"
        finally:
            private.http.close()
    print("Real FFmpeg HLS, seek, queue pause, MP4 reuse, validators, detachment, volume recovery and rebuild passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-derived-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings)
