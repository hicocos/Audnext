"""Exercise default no-copy scans, limits, rechecks and repair in a private cluster."""
import json
import os
from pathlib import Path
import secrets
import tempfile
import time
import uuid

from backend_support import BIN, FFMPEG, AppConnection, Client, cluster, process, run, server


def check(work, env, sql, tracks, extra):
    root, media, api = work / "library", work / "media", BIN / "audiobook-api"
    for folder in (root, media / "covers", media / "tracks"):
        folder.mkdir(parents=True)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    app = work / "app"
    app.mkdir(mode=0o700)
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "listener", "--operator", env=env, input=password)
    library = run(api, "add-library", "listener", "原件测试", root, env=env).splitlines()[-1]
    book = root / "作者" / "第一册"
    book.mkdir(parents=True)
    # One unique embedded title per track. Real FFprobe, no shared inodes.
    sample = work / "sample.m4a"
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=duration=0.5",
        "-c:a", "aac", "-metadata", "title=第999999集", sample)
    audio = sample.read_bytes()
    assert b"999999" in audio
    for index in range(tracks, 0, -1):
        (book / f"{index:06d}.m4a").write_bytes(audio.replace(b"999999", f"{index:06d}".encode(), 1))
    for index in range(extra):
        (root / f"extra-{index}.txt").touch()
    # An unrelated deep branch must not interrupt the rest of the library.
    depth = 55
    root.joinpath(*(["nested"] * depth)).mkdir(parents=True)
    entries = 3 + tracks + extra + depth
    env.update(AB_APP_SOCKET_DIR=str(app), AB_PUBLIC_ORIGIN="https://localhost", AB_WORKER_LISTEN="127.0.0.1:0",
               AB_WORKER_PROBE_MS="100", AB_SCAN_RECONCILE_SECONDS="0",
               AB_SCAN_STABLE_MS="0", AB_MEDIA_DIR=str(media))

    def scan(expect="succeeded", mode="full"):
        job = sql(f"INSERT INTO scan_jobs(library_id,mode) VALUES('{library}','{mode}') RETURNING job_id")
        deadline = time.monotonic() + 40 + tracks * .4
        while time.monotonic() < deadline:
            row = json.loads(sql(f"""SELECT row_to_json(q) FROM (
                SELECT j.state,j.generation,j.error_code,j.processed,j.total,j.probe_calls,j.cache_hits,j.catalog_writes,
                extract(epoch from j.ended_at-j.started_at) AS seconds,
                r.walked_entries,a.counts->'books' AS books FROM scan_jobs j
                LEFT JOIN scan_runs r ON j.job_id=r.job_id AND j.generation=r.execution_generation
                LEFT JOIN scan_attempts a ON j.job_id=a.job_id AND j.generation=a.generation
                WHERE j.job_id='{job}') q"""))
            if row["state"] in ("failed", "succeeded", "cancelled"):
                print(mode, row, flush=True)
                assert row["state"] == expect
                if expect == "succeeded":
                    assert row["generation"] == 1, "unexpected retry"
                    assert row["walked_entries"] == entries
                    assert row["processed"] == row["total"] == tracks
                    assert row["books"] == {"available": 1, "pending": 0, "invalid": 0}
                assert not [p for p in (media / "tracks").iterdir() if not p.name.startswith(".")]
                return row
            if row["processed"] and row["state"] == "running":
                assert row["total"] == tracks
            time.sleep(.15 if tracks < 100 else 1)
        raise AssertionError(row)

    # Explicit installation-specific caps still fail with an actionable code.
    with process(BIN / "audiobook-worker", dict(env, AB_SCAN_MAX_ENTRIES=str(entries - 1)), work / "cap.log"):
        limited = scan("failed")
        assert limited["error_code"] == "SCAN_ENTRY_LIMIT" and limited["walked_entries"] == entries - 1
        assert limited["probe_calls"] == limited["catalog_writes"] == 0
    with process(BIN / "audiobook-worker", env, work / "worker.log"), server(work, env) as client:
        cold = scan()
        assert cold["probe_calls"] == tracks
        assert sql("SELECT count(*) FROM media_contents WHERE snapshot_installed") == "0"
        assert sql("SELECT count(*) FROM media_source_tracks") == str(tracks)
        assert sql("SELECT count(*) FROM scan_object_claims WHERE kind='track'") == "0"
        key = sql("SELECT source_key FROM media_source_versions")
        warm = scan(mode="incremental")
        assert warm["probe_calls"] == warm["catalog_writes"] == 0 and warm["cache_hits"] == tracks
        assert sql("SELECT source_key FROM media_source_versions") == key
        credentials = client.request("/api/v1/auth/login", body=dict(
            username="listener",password=password,transport="bearer",device_name="Test"))
        token = credentials["access_token"]
        latest = sql("SELECT job_id FROM scan_jobs ORDER BY submitted_at DESC LIMIT 1")
        progress = client.request("/api/v1/jobs/" + latest, token)
        assert progress["scan_counts"]["walked_entries"] == entries
        assert progress["scan_counts"]["books"]["available"] == 1
        item = sql("SELECT item_id FROM catalog_items")
        detail = client.request("/api/v1/items/" + item, token)
        assert detail["availability"] == "available"
        timeline = detail["timeline"]
        assert len(timeline["tracks"]) == len(timeline["chapters"]) == tracks
        assert all(track["label"] == f"第{i:06d}集" for i, track in enumerate(timeline["tracks"], 1))
        assert sql("SELECT state FROM media_version_snapshot_states") == "installed"
        assert "relative_path" not in json.dumps(detail)
        version = detail["media_version_id"]
        direct = Client(client.port)
        direct.http = AppConnection(app / "app.sock")
        try:
            payload = dict(device_id=credentials["device"]["device_id"],item_id=item,preference="direct_only",
                           capabilities=dict(formats=[dict(container="mp4",codec="aac")],hls=False))
            call = "/api/v1/playback/sessions"
            idem = {"Idempotency-Key":str(uuid.uuid4())}
            start = time.monotonic()
            opened = direct.request(call, token, body=payload, headers=idem, status=201)
            print("Playback resources", len(opened["resources"]), "opened in", round((time.monotonic()-start)*1000), "ms", flush=True)
            assert len(opened["resources"]) == tracks
            assert int(sql("SELECT max(pg_column_size(response)) FROM catalog_receipts "
                           "WHERE operation='createPlaybackSession'")) < 4096
            for ordinal in {1, tracks, (tracks+1)//2}:
                resource = opened["resources"][ordinal-1]
                offset = audio.index(b"999999")
                data,headers = direct.raw(resource["url"],token,headers={"Range":f"bytes={offset}-{offset+5}"},status=206)
                assert data == f"{ordinal:06d}".encode()
                assert headers["etag"] == resource["etag"]
            assert direct.request(call,token,body=payload,headers=idem,status=201) == opened
            first = opened["resources"][0]
            # New exclusion markers apply immediately, before a scheduled scan.
            ignored = book / ".ignore"
            ignored.touch()
            direct.raw(first["url"], token, headers={"Range": "bytes=0-1"}, status=410)
            ignored.unlink()
            assert sql("SELECT state FROM media_version_snapshot_states") == "faulted"
            assert client.request("/api/v1/items/" + item, token)["status_reason"] == "playback_unavailable"
            errors = client.request("/api/v1/operations/items?library_id=" + library +
                                    "&status=playback_unavailable", token)
            assert len(errors) == 1 and errors[0]["error_code"] == "SOURCE_AUDIO_UNAVAILABLE"
            assert errors[0]["playback_fault"] is None
            repaired = scan()
            assert repaired["probe_calls"] == 0
            # A stale If-Range must not receive a 206 for a different binding.
            original = book / "000001.m4a"
            replacement, headers = direct.raw(first["url"], token,
                headers={"If-Range":first["etag"],"Range":"bytes=0-1"})
            assert replacement == original.read_bytes() and headers["etag"] != first["etag"]
            if tracks < 100:
                # The target is the very same inode, but a symlink leaving the
                # registered root must be refused even with a valid credential.
                saved = work / "saved.m4a"
                original.rename(saved)
                original.symlink_to(saved)
                direct.raw(first["url"], token, headers={"Range":"bytes=0-1"}, status=410)
                original.unlink()
                saved.rename(original)
                assert scan()["probe_calls"] == 1
                direct.raw(first["url"], token, headers={"Range":"bytes=0-1"}, status=206)
        finally:
            direct.http.close()
        assert sql("SELECT source_key FROM media_source_versions") != key
        assert sql("SELECT version_id FROM catalog_items") == version
        assert sql("SELECT state FROM media_version_snapshot_states") == "installed"
        assert sql("SELECT count(*) FROM media_contents WHERE snapshot_installed") == "0"
        print("Read-only source scans, progress, chapter ordering, warm reuse and recovery passed", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-source-") as directory:
        work = Path(directory)
        with cluster(work) as config:
            check(work, *config, int(os.getenv("SCAN_SOURCE_TRACKS", "4")), int(os.getenv("SCAN_EXTRA_ENTRIES", "4")))
