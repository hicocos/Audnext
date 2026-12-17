"""Verify ABS 2.38 migration previews, account binding, apply and retry against a private cluster."""
import argparse
import copy
import json
import os
from pathlib import Path
import runpy
import secrets
import subprocess
import tempfile
import time
import uuid

from backend_support import BIN, FFMPEG, FFPROBE, REPO, cluster, process, run, wait_for


def ident():
    return str(uuid.uuid4())


def fixture(work, env, sql):
    source = work / "source"
    source.mkdir()
    for folder in ("covers", "tracks"):
        (work / "media" / folder).mkdir(parents=True)
    env.update(AB_WORKER_LISTEN="127.0.0.1:0", AB_SCAN_RECONCILE_SECONDS="0", AB_SCAN_STABLE_MS="0",
               AB_MEDIA_DIR=str(work / "media"), AB_FFMPEG=FFMPEG, AB_FFPROBE=FFPROBE)
    run(BIN / "audiobook-api", "bootstrap-user", "listener", env=env, input=secrets.token_urlsafe(24))
    library = sql("INSERT INTO libraries(name) VALUES('Imported') RETURNING library_id")
    listener = sql(f"""INSERT INTO library_grants(library_id,user_id,can_read,can_play)
                       SELECT '{library}',user_id,true,true FROM users RETURNING user_id""")
    with process(BIN / "audiobook-worker", env, work / "worker.log"):
        wait_for(lambda: sql("SELECT count(*) FROM scan_workers"), "1")
    instance, origin, folder, reader = ident(), ident(), ident(), ident()
    date = 1776000000000
    mapping = dict(sourceInstance=instance, libraries={origin: library},
                   roots={folder: str(source)}, users={reader: listener})
    user = dict(id=reader, type="user", isActive=True, mediaProgress=[], bookmarks=[], listeningSessions=[])
    bundle = dict(format=1, serverVersion="2.38.0", sourceInstance=instance, items=[], users=[user],
                  libraries=[dict(id=origin, mediaType="book", lastScan=date, folders=[dict(id=folder, libraryId=origin)])])
    for n in range(2):
        item, media = ident(), ident()
        audio = source / f"{n}.mp3"
        run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", f"sine=frequency={330+110*n}:duration=2",
            "-c:a", "libmp3lame", audio)
        track = dict(index=1, startOffset=0, duration=2, metadata=dict(relPath=audio.name, size=audio.stat().st_size))
        meta = dict(title=f"Book {n}", authors=[dict(name="Example")], narrators=[], series=[])
        bundle["items"].append(dict(id=item, libraryId=origin, folderId=folder, relPath=audio.name,
            isFile=True, isMissing=False, isInvalid=False, media=dict(id=media, duration=2, metadata=meta,
            tags=[], tracks=[track], chapters=[dict(start=0, end=2, title="One")])))
        user["mediaProgress"].insert(0, dict(id=ident(), userId=reader, libraryItemId=item if n else None,
            mediaItemId=media, mediaItemType="book", episodeId=None, duration=2, currentTime=.5005,
            isFinished=False, lastUpdate=date))
        user["bookmarks"].append(dict(libraryItemId=item, time=.733, title="First", createdAt=date))
        user["listeningSessions"].insert(0, dict(id=ident(), userId=reader, libraryItemId=item, bookId=media,
            libraryId=origin, mediaType="book", timeListening=1, updatedAt=date))
    for book, offset in zip(bundle["items"], (.5005, .1235)):
        user["bookmarks"].append(dict(libraryItemId=book["id"], time=offset, title="Second", createdAt=date))
    return bundle, mapping


def export_pages():
    paged = runpy.run_path(str(REPO / "deploy/ops/abs-export.py"))["paged"]
    def get(route):
        page = int(route.split("page=")[1])
        return dict(total=12003, results=[dict(id=i) for i in range(page*100, min(12003, page*100+100))])
    assert [row["id"] for row in paged(get, "/books", "results")] == list(range(12003))
    for rows in ([], [{"id": "repeated"}]):
        try:
            list(paged(lambda _: dict(total=2, results=rows), "/books", "results"))
        except ValueError:
            continue
        raise AssertionError("accepted an incomplete or duplicated page")


def check(work, env, sql):
    export_pages()
    bundle, mapping = fixture(work, env, sql)
    user = bundle["users"][0]
    other = dict(user, id=ident(), mediaProgress=[], listeningSessions=[])
    bundle["users"].append(other)
    api = BIN / "audiobook-api"
    data, bindings = work / "bundle.json", work / "mapping.json"
    fifo, large = work / "fifo", work / "large"
    os.mkfifo(fifo)
    with large.open("wb") as file:
        file.truncate(64 * 1024 * 1024 + 1)
    for bad, reason in ((fifo, "must be a regular file"), (large, "invalid import JSON")):
        output = work / "invalid.json"
        result = subprocess.run([api, "abs-import", "preview", bad, bindings, output],
                                env=env, text=True, capture_output=True, timeout=3)
        assert result.returncode == 1 and reason in result.stdout + result.stderr and not output.exists()

    def preview(*, exact_decimal=False):
        plan = work / (ident() + ".json")
        raw = json.dumps(bundle)
        if exact_decimal:
            raw = raw.replace('"time": 0.5005', '"time": 0.50050000000000001')
        data.write_text(raw)
        bindings.write_text(json.dumps(mapping))
        run(api, "abs-import", "preview", data, bindings, plan, env=env, timeout=15)
        assert plan.stat().st_mode & 0o077 == 0
        result = json.loads(plan.read_text())
        assert result["format"] == 2 and result["storage_id"] == sql("SELECT storage_id FROM scan_limits")
        assert [row["source_item"] for row in result["items"]] == [row["id"] for row in bundle["items"]]
        return plan, result["items"]

    def apply(plan, status=0, retry=None):
        batch = ident()
        command = [api, "abs-import", "apply", data, bindings, plan, batch]
        if retry:
            command.append(retry)
        result = subprocess.run(command, env=env, text=True, capture_output=True, timeout=20)
        assert result.returncode == status, (result.stdout, result.stderr)
        events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
        return batch, [r for r in events if r.get("event") in ("abs_import_batch", "abs_import_object")]

    plan, items = preview()
    # Large regular files remain digest-bound, and a second preview must
    # never clobber a previous approval. Generate padding without a large object.
    with large.open("wb") as output:
        output.write(data.read_bytes())
        for _ in range(65):
            output.write(b" " * 1024**2)
    large_plan = work / "large-plan.json"
    run(api, "abs-import", "preview", large, bindings, large_plan, env=env, timeout=40)
    previous = large_plan.read_bytes()
    assert json.loads(previous)["items"] == items
    result = subprocess.run([api, "abs-import", "preview", data, bindings, large_plan], env=env, capture_output=True)
    assert result.returncode != 0 and large_plan.read_bytes() == previous
    assert not list(work.glob(".abs-plan-*.tmp"))
    for book, offset in zip(items, (501, 124)):
        assert book["outcome"] == "added", book
        rows = book["listening"]
        assert [r["kind"] for r in rows[:-1]] == ["progress", "bookmark", "bookmark", "history"]
        assert [r["source_book_ms"] for r in rows[:-1]] == [501, 733, offset, None]
        assert rows[-1]["reason"] == "NO_EXPLICIT_USER_BINDING" and rows[-1]["records"] == 2
    assert sql("SELECT count(*) FROM catalog_items") == "0"
    # Approval is tied to the exact input bytes. A rejected plan must leave no batch.
    original = data.read_bytes()
    data.write_bytes(original + b"\n")
    apply(plan, status=1)
    assert sql("SELECT count(*) FROM abs_import_batches") == "0"
    data.write_bytes(original)
    # Force the last write of the first book to fail. The next book may commit,
    # and retry must not duplicate it or recover half-written personal state.
    first = bundle["items"][0]["id"]
    sql(f"""ALTER TABLE abs_import_listening ADD CONSTRAINT fail_history
            CHECK (source_item <> '{first}' OR kind <> 'history')""")
    failed, events = apply(plan, status=1)
    assert events[0]["reason"] == "DATABASE_23514" and events[-1]["state"] == "partial"
    assert sql("SELECT count(*) FROM abs_import_items") == "1"
    assert sql("SELECT count(*) FROM user_bookmarks") == "2"
    assert sql("SELECT count(*) FROM user_progress") == "1"
    assert sql("SELECT count(*) FROM user_completion") == "1"
    sql("ALTER TABLE abs_import_listening DROP CONSTRAINT fail_history")
    _, events = apply(plan, retry=failed)
    assert events[-1]["state"] == "complete"
    assert sql("SELECT count(*) FROM abs_import_users") == "1"
    assert sql("SELECT count(*) FROM abs_import_listening") == "8"
    assert sql("SELECT sum(listened_ms) FROM abs_import_listening") == "2000"
    assert sql("SELECT count(*) FROM user_bookmarks") == "4"
    assert sql("SELECT count(*) FROM user_progress") == "2"

    plan, items = preview()
    assert all(row["outcome"] == "reused" for row in items)
    assert all(r["reason"] == "DURABLE_RECEIPT" for row in items for r in row["listening"][:-1])
    # Revalidate a grant changed after approval. Reinstatement must make this exact plan retryable.
    sql("UPDATE library_grants SET can_play=false")
    batch, events = apply(plan, status=1)
    assert events[-1]["state"] == "partial"
    assert events[0]["listening"][0]["reason"] == "TARGET_ACCOUNT_OR_GRANT_INELIGIBLE"
    sql("UPDATE library_grants SET can_play=true")
    _, events = apply(plan, retry=batch)
    assert events[-1]["state"] == "complete" and events[-1]["retry_of"] == batch
    assert sql("SELECT count(*) FROM abs_import_listening") == "8"
    assert sql("SELECT count(*) FROM user_bookmarks") == "4"
    assert sql("SELECT count(*) FROM abs_import_versions") == "2"

    # Local progress and a matching local bookmark can predate their ABS
    # receipts. Import the receipt without replacing the listener's changes.
    second = bundle["items"][1]["id"]
    item = sql(f"SELECT item_id FROM abs_import_items WHERE source_item='{second}'")
    sql(f"""DELETE FROM abs_import_listening WHERE source_item='{second}'
                AND (kind='progress' OR source_key='0.733');
            UPDATE user_bookmarks SET note='My note' WHERE item_id='{item}' AND note='First';
            UPDATE user_progress SET position=position || '{{"book_ms":888,"track_ms":888}}'::jsonb
                WHERE item_id='{item}';
            UPDATE user_completion SET completed=true WHERE item_id='{item}'""")
    plan, items = preview()
    assert [r["reason"] for r in items[1]["listening"][:2]] == ["LOCAL_STATE_WINS"] * 2
    _, events = apply(plan)
    assert [r["outcome"] for r in events[1]["listening"][:2]] == ["preserved"] * 2
    assert sql(f"SELECT position->>'book_ms' FROM user_progress WHERE item_id='{item}'") == "888"
    assert sql(f"SELECT completed FROM user_completion WHERE item_id='{item}'") == "t"
    assert sql(f"SELECT count(*) FROM user_bookmarks WHERE item_id='{item}' AND note='My note'") == "1"
    assert sql("SELECT count(*) FROM user_bookmarks") == "4"
    assert sql("SELECT count(*) FROM abs_import_listening WHERE result='preserved'") == "2"

    def reasons():
        return [r["reason"] for r in preview()[1][0]["listening"]]

    # Simulate the legacy floating-point result of 0.5005 * 1000. A changed
    # local note must survive, while a pristine bookmark can be repaired in place.
    key = "source_key='0.5005' AND kind='bookmark'"
    bookmark = sql(f"SELECT target_bookmark FROM abs_import_listening WHERE {key}")
    sql(f"""UPDATE abs_import_listening SET source_book_ms=500 WHERE {key};
            UPDATE user_bookmarks SET position=position || '{{"book_ms":500,"track_ms":500}}'::jsonb,
                note='Local' WHERE bookmark_id='{bookmark}'""")
    assert reasons()[2] == "LEGACY_BOOKMARK_LOCAL_STATE_PRESERVED"
    sql(f"UPDATE user_bookmarks SET note='Second' WHERE bookmark_id='{bookmark}'")
    assert reasons()[2] == "LEGACY_BOOKMARK_ROUNDING_REPAIR_PLANNED"
    plan, items = preview(exact_decimal=True)
    repair = items[0]["listening"][2]
    assert repair["source_key"] == "0.50050000000000001" and repair["target_bookmark"] == bookmark
    assert repair["reason"] == "LEGACY_BOOKMARK_ROUNDING_REPAIR_PLANNED"
    _, events = apply(plan)
    assert events[0]["listening"][2]["reason"] == "LEGACY_BOOKMARK_ROUNDING_REPAIRED"
    assert sql(f"SELECT source_book_ms,corrected_from_ms FROM abs_import_listening WHERE {key}") == "501|500"
    assert sql(f"SELECT revision,position->>'book_ms' FROM user_bookmarks WHERE bookmark_id='{bookmark}'") == "2|501"
    # A book can accumulate more receipts than fit in a single import batch.
    sql(f"""INSERT INTO abs_import_listening(source_instance,source_user,source_item,kind,source_key,listened_ms,result)
            SELECT source_instance,source_user,source_item,'history',gen_random_uuid()::text,0,'imported'
            FROM abs_import_listening CROSS JOIN generate_series(1,513) WHERE {key}""")
    assert reasons()[:4] == ["DURABLE_RECEIPT"] * 4
    user["listeningSessions"][-1]["timeListening"] = 2
    assert reasons()[3] == "SOURCE_HISTORY_CHANGED"

    listener = mapping["users"].pop(user["id"])
    mapping["users"][other["id"]] = listener
    assert reasons() == ["NO_EXPLICIT_USER_BINDING", "TARGET_USER_ALREADY_BOUND"]
    mapping["users"] = {user["id"]: ident(), other["id"]: ident()}
    assert reasons() == ["SOURCE_USER_BOUND_OR_ERASED", "TARGET_ACCOUNT_OR_GRANT_INELIGIBLE"]
    mapping["users"] = {user["id"]: listener}
    user["isActive"] = False
    assert reasons()[0] == "SOURCE_ACCOUNT_INELIGIBLE"
    user["isActive"] = True
    # An explicit libraryItemId takes priority over an inconsistent mediaItemId.
    user["mediaProgress"][-1].update(libraryItemId=bundle["items"][0]["id"], mediaItemId=ident())
    user["bookmarks"].append(dict(user["bookmarks"][0], time=.7331))
    issues = reasons()
    assert issues[0] == "SOURCE_PROGRESS_IDENTITY_MISMATCH"
    assert issues.count("SOURCE_BOOKMARK_MILLISECOND_COLLISION") == 2
    user["bookmarks"] = [user["bookmarks"][0]] * 513
    assert reasons().count("SOURCE_BOOKMARK_MILLISECOND_COLLISION") == 513
    assert sql("SELECT count(*) FROM abs_import_batches") == "6"
    # The write batch boundary is independent of how many valid records a
    # single user has. Import across two boundaries and replay all receipts.
    old = (user["mediaProgress"], user["bookmarks"], user["listeningSessions"])
    user["mediaProgress"], user["bookmarks"] = [], []
    user["listeningSessions"] = [dict(old[2][-1], id=ident()) for _ in range(1025)]
    plan, items = preview()
    assert len(items[0]["listening"]) == 1026 and all(
        r["kind"] == "history" for r in items[0]["listening"][:-1])
    _, events = apply(plan)
    assert events[-1]["state"] == "complete"
    assert reasons().count("DURABLE_RECEIPT") == 1025
    user["mediaProgress"], user["bookmarks"], user["listeningSessions"] = old
    # A null target is an erasure marker.
    sql("UPDATE abs_import_users SET target_user=NULL")
    assert reasons()[0] == "SOURCE_USER_BOUND_OR_ERASED"
    mapping["users"] = {}
    assert reasons() == ["NO_EXPLICIT_USER_BINDING"] * 2
    return bundle, mapping


def scale(work, env, sql, bundle, mapping, count):
    # One tiny original shared by independent ABS books isolates migration costs.
    sql("""INSERT INTO users(username,password_hash)
           SELECT 'reader'||n,password_hash FROM users,generate_series(1,63) n WHERE username='listener';
           INSERT INTO library_grants(library_id,user_id,can_read,can_play)
           SELECT library_id,user_id,true,true FROM libraries CROSS JOIN users ON CONFLICT DO NOTHING""")
    targets = sql("SELECT user_id FROM users ORDER BY username").splitlines()
    assert len(targets) == 64
    mapping["users"] = {}
    mapping["sourceInstance"] = bundle["sourceInstance"] = ident()
    books = [copy.deepcopy(bundle["items"][0]) for _ in range(count)]
    for index, book in enumerate(books):
        book["id"], book["media"]["id"] = ident(), ident()
        book["media"]["metadata"]["title"] = f"Demo {index}"
    template = bundle["users"][0]
    bundle.update(items=books, users=[])
    for target in targets:
        reader = ident()
        mapping["users"][reader] = target
        bundle["users"].append(dict(id=reader, type="user", isActive=True,
            mediaProgress=[dict(template["mediaProgress"][0], id=ident(), userId=reader,
                libraryItemId=None, mediaItemId=b["media"]["id"]) for b in reversed(books)],
            bookmarks=[dict(template["bookmarks"][0], libraryItemId=b["id"]) for b in reversed(books)],
            listeningSessions=[dict(template["listeningSessions"][0], id=ident(), userId=reader,
                libraryItemId=b["id"], bookId=b["media"]["id"]) for b in books]))
    data, bindings, plan = work / "books.json", work / "accounts.json", work / "preview.json"
    data.write_text(json.dumps(bundle))
    bindings.write_text(json.dumps(mapping))
    start = time.monotonic()
    run(BIN / "audiobook-api", "abs-import", "preview", data, bindings, plan, env=env, timeout=90)
    elapsed = time.monotonic() - start
    items = json.loads(plan.read_text())["items"]
    assert [row["source_item"] for row in items] == [b["id"] for b in books]
    for row in items:
        assert row["outcome"] == "added"
        assert [r["target_user"] for r in row["listening"]] == [t for t in targets for _ in range(3)]
        assert all(r["reason"] == "NEW_TARGET_BOOK" for r in row["listening"])
    print(f"Preview of {count} books, 64 accounts, {count * 192} listening records in {elapsed:.3f} s")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--books", type=int, default=0, help="also measure a 64-account preview")
    args = parser.parse_args()
    if args.books < 0:
        parser.error("choose a nonnegative number of books")
    with tempfile.TemporaryDirectory(prefix="ab-import-") as directory:
        work = Path(directory)
        with cluster(work) as (env, sql):
            bundle, mapping = check(work, env, sql)
            if args.books:
                scale(work, env, sql, bundle, mapping, args.books)
    print("ABS import preview, user binding, positions, receipt replay, revocation and retry passed")
