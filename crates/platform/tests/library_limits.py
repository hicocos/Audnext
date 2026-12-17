"""Production-size boundary regressions. All inputs are disposable and synthetic."""
import argparse
import json
from pathlib import Path
import secrets
import struct
import tempfile
import time
from urllib.parse import urlencode
import uuid

from backend_support import BIN, FFMPEG, cluster, process, run, server


CHAPTERS = 6416


def picker(base, client, token):
    route = "/api/v1/admin/scan-directories?"
    names = sorted([f"目录 & + % # {n:04d}" for n in range(549)] + ["书架", "Étagère"])
    for name in reversed(names):
        (base / name).mkdir()
    for i in range(CHAPTERS):
        (base / f"{i}.m4a").touch()
    (base / ".hidden").mkdir()
    (base / "link").symlink_to(base / names[-1])
    (base / "link.m4a").symlink_to(base / "1.m4a")
    page = client.request(route, token)
    first = page["next_cursor"]
    seen, pages = [], 0
    while True:
        assert page["audio_files"] == CHAPTERS
        assert page["total_pages"] == 3
        assert page["truncated"] == bool(page["next_cursor"])
        seen.extend(item["name"] for item in page["items"])
        pages += 1
        if not page["next_cursor"]:
            break
        assert pages < 4
        page = client.request(route + urlencode({"cursor": page["next_cursor"]}), token)
    assert seen == names and pages == 3
    client.request(route + urlencode({"cursor": first, "path": names[0]}), token, status=409)
    (base / "new").mkdir()
    client.request(route + urlencode({"cursor": first}), token, status=409)
    client.request(route + urlencode({"cursor": "x:../a"}), token, status=422)
    assert client.request(route + urlencode({"path": names[255]}), token)["items"] == []
    print(f"Directory browser: {len(names)} folders, {CHAPTERS} tracks, {pages} pages, stale cursors rejected")


def sources(root, large):
    # Make a genuine FFprobe timeline larger than 1 MiB even with compact JSON.
    tags = ";FFMETADATA1\n" + "".join(
        f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={n * 10}\nEND={n * 10 + 10}\ntitle=第{n+1}章 {'山海故事' * 10}\n"
        for n in range(CHAPTERS))
    common = (FFMPEG, "-v", "error", "-f", "lavfi", "-i", "anullsrc=sample_rate=16000:cl=mono:duration=65")
    run(*common, "-f", "ffmetadata", "-i", "pipe:0", "-map", "0:a", "-map_chapters", "1",
        "-c:a", "aac", "-f", "mp4", root / "Embedded.m4b", input=tags)
    for name in ("Native", "ABS", "Text"):
        (root / name).mkdir()
        run(*common, "-c:a", "aac", root / name / "audio.m4a")
    (root / "Native/book.json").write_text("\ufeff" + json.dumps({"chapters": [
        dict(title=f"第{n+1}章", start_ms=n*10, end_ms=n*10+10) for n in range(CHAPTERS)]}))
    (root / "ABS/metadata.json").write_text(json.dumps({
        "ignored": "x" * (4 * 1024**2), "chapters": [
            dict(title=f"第{n+1}章", start=n/100, end=(n+1)/100) for n in range(CHAPTERS)]}))
    (root / "Text/desc.txt").write_text("长简介" * 16000)
    (root / "Text/book.opf").write_text(
        '<package xmlns:dc="urn:dc"><metadata><dc:language>zh</dc:language></metadata><manifest>' +
        "".join(f'<item id="t{n}" href="audio{n}.m4a"/>\n' for n in range(CHAPTERS)) +
        "</manifest><spine>" + "".join(f'<itemref idref="t{n}"/>\n' for n in range(CHAPTERS)) +
        "</spine></package>")
    (root / "Text/book.nfo").write_text("Unused: " + "甲" * 100000 + "\nPublisher: 本社\n")
    (root / "Text/reader.txt").write_text("某人\n" + "乙" * 100000)
    if large:
        # An ISO free-space box is legal input. Keep it sparse: no large media fixture in Git.
        path = root / "Archive.m4a"
        run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=duration=0.5", "-c:a", "aac", path)
        size = 516 * 1024**2
        with path.open("ab") as out:
            out.write(struct.pack(">I4sQ", 1, b"free", size))
            out.truncate(path.stat().st_size + size)


def job_result(sql, job):
    deadline = time.monotonic() + 150
    while time.monotonic() < deadline:
        row = json.loads(sql(f"""SELECT row_to_json(r) FROM (
            SELECT state, error_code, generation, processed, probe_calls, cache_hits, catalog_writes,
            extract(epoch FROM ended_at-started_at) AS seconds FROM scan_jobs WHERE job_id='{job}') r"""))
        if row["state"] in ("succeeded", "failed", "cancelled"):
            print(row, flush=True)
            return row
        time.sleep(.2)
    raise TimeoutError(row)


def more_roots(work, library, sql):
    rows = []
    for i in range(1024):
        path = work / f"extra-{i}"
        path.mkdir()
        marker = str(uuid.uuid4())
        (path / ".audiobook-root").write_text(marker)
        st = path.stat()
        rows.append(f"('{library}','{path}','{st.st_dev}','{st.st_ino}','{marker}','online')")
    sql("INSERT INTO library_roots(library_id,absolute_path,device,inode,marker,availability) VALUES " +
        ",".join(rows))


def scanning(work, env, sql, library, client, token, large):
    tracks = 4 + int(large)
    worker = BIN / "audiobook-worker"

    def scan(mode="full"):
        job = sql(f"INSERT INTO scan_jobs(library_id,mode) VALUES('{library}','{mode}') RETURNING job_id")
        result = job_result(sql, job)
        assert result["state"] == "succeeded" and result["generation"] == 1
        assert result["processed"] == tracks
        return result

    def archive():
        item, version = sql("SELECT item_id,version_id FROM catalog_items WHERE title='Archive'").split("|")
        result = client.request("/api/v1/jobs", token, status=202, body=dict(
            type="prebuild", item_id=item, media_version_id=version, profile="aac-mp4"))
        return job_result(sql, result["job_id"])

    # Simulate the cached refusal left by the former 1 MiB configuration.
    limited = dict(env, AB_SCAN_PROBE_BYTES="1048576", AB_TRANSCODE_ATTEMPT_MIB="1")
    with process(worker, limited, work / "limited.log"):
        assert scan()["probe_calls"] == tracks
        assert sql("SELECT count(*) FROM scan_locations WHERE diagnostic='PROBE_OUTPUT_LIMIT'") == "1"
        if large:
            assert archive()["error_code"] == "DERIVED_LIMIT"
            assert sql("SELECT count(*) FROM derived_files") == "0"

    with process(worker, env, work / "default.log"):
        repaired = scan()
        assert repaired["probe_calls"] == 1 and repaired["cache_hits"] == tracks - 1
        assert sql("SELECT count(*) FROM catalog_items WHERE availability='available'") == str(tracks)
        assert sql("SELECT count(*) FROM scan_locations WHERE diagnostic IS NOT NULL") == "0"
        assert sql("SELECT length(metadata->'fields'->>'description') FROM catalog_items WHERE title='Text'") == "8192"
        for name in ("Native", "Embedded", "ABS"):
            item = sql(f"SELECT item_id FROM catalog_items WHERE title='{name}'")
            chapters = client.request("/api/v1/items/" + item, token)["timeline"]["chapters"]
            assert len(chapters) == CHAPTERS and chapters[-1]["title"].startswith(f"第{CHAPTERS}章")
        warm = scan("incremental")
        assert warm["probe_calls"] == warm["catalog_writes"] == 0 and warm["cache_hits"] == tracks
        if large:
            assert archive()["state"] == "succeeded"
            assert sql("SELECT count(*) FROM derived_files WHERE kind='artifacts'") == "1"
            more_roots(work, library, sql)
            assert scan()["probe_calls"] == 0
            assert sql("SELECT count(*) FROM scan_runs WHERE state='complete' AND job_id="
                       "(SELECT job_id FROM scan_jobs ORDER BY submitted_at DESC LIMIT 1)") == "1025"
        assert sql("SELECT count(*) FROM media_contents WHERE snapshot_installed") == "0"
        assert not any(p for p in (work / "media/tracks").iterdir() if not p.name.startswith("."))
    print("Long native, embedded, ABS chapters and text; explicit limits, selective repair and reuse passed")


def collections(client, token, sql, library, large):
    count = 4203 if large else 121
    books = sql(f"""INSERT INTO catalog_items(library_id,title,title_key,search_fields,metadata,availability)
        SELECT '{library}','题'||i,'题'||i,ARRAY['题'], '{{}}','unavailable'
        FROM generate_series(1,{count}) i RETURNING item_id""").splitlines()
    route = "/api/v1/me/collections"
    cid = str(uuid.uuid4())
    def save(revision, base, ids, status=200, key=None):
        return client.request(route + "/" + cid, token, method="PUT", status=status,
            body=dict(expected_revision=revision, name="书单", base_item_ids=base, item_ids=ids),
            headers={"Idempotency-Key": key or str(uuid.uuid4())})

    def read():
        rows = client.request(route + "?preview=true&collection_id=" + cid, token)["items"]
        assert len(rows) == 1
        return [r["item_id"] for r in rows[0]["items"]]

    revision = 0
    for i in range(0, len(books), 512):
        revision = save(revision, [], books[i:i+512])["revision"]
    assert read() == books
    assert save(revision - 1, [], [], 409)["code"] == "REVISION_MISMATCH"
    save(revision, [], [books[0]] * 2, 422)
    sql(f"UPDATE catalog_items SET hidden=true WHERE item_id='{books[49]}'")
    assert books[49] not in read()
    def summary(member):
        return client.request(route + "?summary=true&contains_item=" + member, token)["items"][-1]
    hidden = summary(books[49])
    assert not hidden["contains_item"] and hidden["item_count"] == len(books) - 1 and not hidden["items"]
    assert summary(books[50])["contains_item"]
    save(revision, [], [books[49]], 404)
    key = str(uuid.uuid4())
    swap = [books[48], books[50]]
    updated = save(revision, swap, swap[::-1], key=key)
    assert save(revision, swap, swap[::-1], key=key) == updated
    sql(f"UPDATE catalog_items SET hidden=false WHERE item_id='{books[49]}'")
    books[48], books[50] = books[50], books[48]
    assert read() == books
    save(updated["revision"], [books[99]], [])
    assert read() == books[:99] + books[100:]
    for i in range(21):
        cid = str(uuid.uuid4())
        assert save(0, [], [])["revision"] == 1
    assert len(client.request(route, token)["items"]) == 23
    print(f"Collection: {count} members, partial updates, hidden members, conflicts and replay passed")


def check(work, env, sql, large):
    base, root = work / "picker", work / "books"
    for directory in (base, root, work / "media/covers", work / "media/tracks"):
        directory.mkdir(parents=True)
    for directory in (base, root):
        (directory / ".audiobook-root").write_text(str(uuid.uuid4()))
    password = secrets.token_urlsafe(24)
    api = BIN / "audiobook-api"
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=password)
    library = run(api, "add-library", "operator", "QA", root, env=env).splitlines()[-1]
    env.update(AB_SCAN_BASE_DIR=str(base), AB_PUBLIC_ORIGIN="https://localhost",
               AB_WORKER_LISTEN="127.0.0.1:0", AB_WORKER_PROBE_MS="100", AB_SCAN_RECONCILE_SECONDS="0",
               AB_SCAN_STABLE_MS="0", AB_MEDIA_DIR=str(work / "media"))
    sources(root, large)
    with server(work, env) as client:
        token = client.login("operator", password)
        picker(base, client, token)
        scanning(work, env, sql, library, client, token, large)
        collections(client, token, sql, library, large)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--long", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ab-limits-") as directory:
        with cluster(Path(directory)) as config:
            check(Path(directory), *config, args.long)
