"""Exercise cover backfill, validators and the read-only fallback in a disposable cluster."""
import hashlib
from pathlib import Path
import secrets
import shutil
import tempfile
import uuid

from backend_support import BIN, FFMPEG, cluster, process, run, server, wait_for
from scan_recognition import mp3


def image(path, color, size):
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", f"color=c={color}:s={size}",
        "-frames:v", "1", "-threads", "1", path)
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check(work, env, sql):
    root, media = work / "library", work / "media"
    cache = media / "thumbnails"
    for folder in (root, media / "covers", media / "tracks"):
        folder.mkdir(parents=True)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    env.update(AB_PUBLIC_ORIGIN="https://localhost", AB_WORKER_LISTEN="127.0.0.1:0",
               AB_WORKER_PROBE_MS="100", AB_SCAN_RECONCILE_SECONDS="0", AB_SCAN_STABLE_MS="0",
               AB_MEDIA_DIR=str(media))
    api, worker = BIN / "audiobook-api", BIN / "audiobook-worker"
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "trial", "--operator", env=env, input=password)
    library = run(api, "add-library", "trial", "test", root, env=env).splitlines()[-1]
    metrics_token = run(api, "metrics-token", env=env).splitlines()[-1]

    def scan():
        job = sql(f"INSERT INTO scan_jobs(library_id, mode) VALUES ('{library}', 'full') RETURNING job_id")
        wait_for(lambda: sql(f"SELECT state FROM scan_jobs WHERE job_id='{job}'"), "succeeded", timeout=25)

    def url(name):
        result = sql(f"""SELECT '/api/v1/media/'||i.version_id||'/covers/'||i.cover_id
                         FROM catalog_items i JOIN scan_locations l USING(item_id)
                         WHERE l.relative_path='{name}'""")
        assert result
        return result

    def metrics(client):
        return client.raw("/metrics", metrics_token)[0].decode()

    for name in ("first", "shared", "small"):
        mp3(root / name / "01.mp3", title=name)
    original = root / "first/cover.jpg"
    first_hash = image(original, "red", "640x800")
    shutil.copyfile(original, root / "shared/cover.jpg")
    tiny = root / "small/cover.png"
    tiny_hash = image(tiny, "lime", "64x80")
    stored = media / "covers" / f"{first_hash}.jpg"
    large_cache = cache / f"{first_hash}.jpg.v1"
    tiny_cache = cache / f"{tiny_hash}.png.v1"

    # Simulate a pre-upgrade library with only source covers and browser ETags.
    disabled = dict(env, AB_THUMBNAIL_PREBUILD="0")
    with process(worker, disabled, work / "legacy.log"):
        scan()
    assert not cache.exists()
    assert stored.read_bytes() == original.read_bytes()
    base = url("first")
    with server(work, disabled) as client:
        token = client.login("trial", password)
        old = {}
        for width in (120, 240, 360, 480):
            data, headers = client.raw(f"{base}/{width}", token)
            old[width] = data, headers["ETag"]
            assert headers["Content-Type"] == "image/jpeg"
        assert 'ab_cover_requests_total{result="miss"} 4\n' in metrics(client)

    # With no cache settings both processes use the existing media volume.
    # Backfill needs neither the original audio nor the cover beside it.
    assert not any(key.startswith("AB_THUMBNAIL_") for key in env)
    offline = work / "offline"
    root.rename(offline)
    with process(worker, env, work / "backfill.log"):
        wait_for(lambda: large_cache.is_file() and tiny_cache.is_file(), True, timeout=20)
    offline.rename(root)
    assert set(cache.iterdir()) == {large_cache, tiny_cache}
    assert sql("SELECT count(*) FROM scan_jobs") == "1"
    unchanged = large_cache.read_bytes()
    preview = f"{base}/240"
    condition = {"If-None-Match": "W/" + old[240][1]}
    # Turning off prebuild must not read, refresh or remove existing files.
    untouched = large_cache.stat()
    with process(worker, disabled, work / "disabled.log"), server(work, disabled) as client:
        data, headers = client.raw(preview, token)
        assert (data, headers["ETag"]) == old[240]
        assert 'ab_cover_requests_total{result="miss"} 1\n' in metrics(client)
        scan()
    assert large_cache.read_bytes() == unchanged
    assert large_cache.stat().st_mtime_ns == untouched.st_mtime_ns
    assert 'thumbnail_cache_reconciled' not in (work / "disabled.log").read_text()
    with server(work, env) as client:
        data, headers = client.raw(preview, token, headers=condition, status=304)
        assert not data and headers["ETag"] == old[240][1]
        assert headers["Cache-Control"] == "private, no-cache"
        assert 'ab_cover_requests_total{result="validated"} 1\n' in metrics(client)
        for width, expected in old.items():
            data, headers = client.raw(f"{base}/{width}", token, headers={"Range": "bytes=0-1"})
            assert (data, headers["ETag"]) == expected
            assert headers["Accept-Ranges"] == "none"
        data, headers = client.raw(preview, token, method="HEAD")
        assert not data and int(headers["Content-Length"]) == len(old[240][0])
        assert headers["ETag"] == old[240][1]
        client.raw(preview, token, headers=condition, method="HEAD", status=304)
        small, headers = client.raw(url("small") + "/360", token)
        assert small == tiny.read_bytes() and headers["Content-Type"] == "image/png"
        shared, headers = client.raw(url("shared") + "/240", token, headers=condition)
        assert shared == old[240][0] and headers["ETag"] != old[240][1]
        assert 'ab_cover_requests_total{result="disk"} 5\n' in metrics(client)
        assert 'ab_cover_requests_total{result="miss"}' not in metrics(client)
        client.raw(base + "/128", token, status=400)
        client.raw(preview, headers=condition, status=401)
        sql(f"UPDATE library_grants SET can_read=false WHERE library_id='{library}'")
        client.raw(preview, token, headers=condition, status=404)
        sql(f"UPDATE library_grants SET can_read=true WHERE library_id='{library}'")
        stored.rename(work / "missing.jpg")
        client.raw(preview, token, headers=condition, status=410)
        (work / "missing.jpg").rename(stored)

    # Keep the size intact. A damaged payload must not be served or poison RAM.
    large_cache.write_bytes(unchanged[:-1] + bytes([unchanged[-1] ^ 1]))
    with server(work, dict(env, AB_THUMBNAIL_MEMORY_MIB="0")) as client:
        data, headers = client.raw(base + "/480", token)
        assert (data, headers["ETag"]) == old[480]
        assert 'ab_cover_requests_total{result="miss"} 1\n' in metrics(client)
        assert large_cache.read_bytes() != unchanged
    with process(worker, env, work / "repair.log"):
        wait_for(lambda: large_cache.is_file() and large_cache.read_bytes() == unchanged, True, timeout=20)
        # Both original books share the first image. Replacing just one must
        # keep it. Removing the final reference may prune only the cache.
        blue = work / "blue.jpg"
        blue_hash = image(blue, "blue", "512x640")
        blue_cache = cache / f"{blue_hash}.jpg.v1"
        shutil.copyfile(blue, original)
        scan()
        wait_for(blue_cache.is_file, True, timeout=20)
        assert large_cache.read_bytes() == unchanged and url("first") != base
        shutil.copyfile(blue, root / "shared/cover.jpg")
        scan()
        wait_for(large_cache.exists, False, timeout=20)
        assert stored.is_file() and blue_cache.is_file() and tiny_cache.is_file()
    print("Thumbnail generation, validators, access, fallback, repair and cleanup passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-thumbs-") as directory:
        with cluster(Path(directory)) as settings:
            check(Path(directory), *settings)
