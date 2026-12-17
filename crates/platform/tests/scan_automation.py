"""Real watcher events on a disposable filesystem, two workers and PostgreSQL."""
from contextlib import ExitStack
import os
from pathlib import Path
import re
import secrets
import shlex
import tempfile
import time
import uuid

from backend_support import BIN, Client, FFMPEG, FFPROBE, cluster, free_port, process, run, server, wait_for


def scheduling_bursts(sql):
    """Exercise the actual worker statement, including conflict checks and queue limits."""
    statement = (Path(__file__).parents[1] / "queries/schedule_scans.sql").read_text()
    for nested in (False, True):
        path = ("CASE WHEN n%6=0 THEN '作者/'||n ELSE '作者/'||(n-n%6)||'/目录/'||n END"
                if nested else "'目录/'||n")
        expected = 4 if nested else 64
        result = sql(f"""
            BEGIN;
            WITH libs AS (
                INSERT INTO libraries(name) SELECT '压力测试'||n FROM generate_series(1,16) n
                RETURNING library_id
            ), roots AS (
                INSERT INTO library_roots(library_id,absolute_path,device,inode,marker)
                SELECT library_id,'/test/'||library_id,'1',row_number() OVER()::text,gen_random_uuid()
                FROM libs RETURNING root_id
            ), changes AS (
                SELECT root_id, {path} AS path, n%3=0 AS hot FROM roots CROSS JOIN generate_series(1,1024) n
            )
            INSERT INTO scan_changes(root_id,path,path_hash,changed_at)
                SELECT root_id,path,sha256(convert_to(path,'UTF8')),
                    now()-CASE WHEN hot THEN interval '1 second' ELSE interval '80 seconds' END FROM changes;
            SET LOCAL ROLE ab_worker;
            SET LOCAL statement_timeout='2s';
            PREPARE schedule(int,bigint) AS {statement};
            SAVEPOINT recently_checked;
            EXECUTE schedule(900,64);
            EXECUTE schedule(900,64);
            SELECT count(*),count(DISTINCT library_id),min(cardinality(local_paths)),max(cardinality(local_paths))
            FROM scan_jobs WHERE automatic;
            SELECT count(*) FROM scan_changes;
            -- Rotating uploads keep refreshing the oldest pending path.
            -- They must not postpone a root check indefinitely.
            ROLLBACK TO recently_checked;
            UPDATE library_roots SET reconciled_at=now()-interval '2 hours';
            EXECUTE schedule(900,64);
            SELECT count(*) FROM scan_jobs WHERE automatic AND local_paths IS NULL;
            SELECT count(*) FROM scan_changes;
            ROLLBACK;
        """, "-U", "postgres")
        assert result == (f"16|16|{expected}|{expected}\n{16*(1024-expected)}"
                          f"\n16\n{16*(1024//3)}"), result
    print("16 libraries, 16384 paths, ancestor conflicts, batch limits and rotating uploads passed", flush=True)


def check(work, env, sql):
    scheduling_bursts(sql)
    root = work / "books"
    book = root / "作者" / "第一册"
    book.mkdir(parents=True)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    password = secrets.token_urlsafe(24)
    api, worker = BIN / "audiobook-api", BIN / "audiobook-worker"
    for user, flags in (("manager", ["--operator"]), ("listener", [])):
        run(api, "bootstrap-user", user, *flags, env=env, input=password)
    library = run(api, "add-library", "manager", "主书库", root, env=env).splitlines()[-1]
    rid = sql("SELECT root_id FROM library_roots")
    root_url = f"/api/v1/operations/libraries/{library}/roots"
    sample = work / "test.mp3"
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=duration=0.6", "-c:a", "libmp3lame", sample)
    audio = sample.read_bytes()
    (book / "01.mp3").write_bytes(audio)
    # The unrelated book must never be touched by a scoped scan.
    other = root / "无变化"
    other.mkdir()
    for n in range(12):
        (other / f"{n}.mp3").write_bytes(audio)
    gate, entered, probe = work / "hold", work / "entered", work / "probe"
    probe.write_text(f"""#!/bin/sh
if test -f {shlex.quote(str(gate))}; then
    touch {shlex.quote(str(entered))}
    while test -f {shlex.quote(str(gate))}; do sleep .05; done
fi
exec {shlex.quote(FFPROBE)} "$@"
""")
    probe.chmod(0o700)
    env.update(AB_WORKER_PROBE_MS="100", AB_MEDIA_DIR=str(work / "media"),
               AB_SCAN_RECONCILE_SECONDS="3600", AB_SCAN_STABLE_MS="0", AB_FFPROBE=str(probe),
               AB_WORKER_DB_CONNECTIONS="1", AB_WORKER_INSTANCES="2")
    overview = "/api/v1/admin/operations"
    policy = overview + "/scan-automation"
    jobs = "/api/v1/jobs"
    ports = [free_port(), free_port()]

    def start(stack, n):
        stack.enter_context(process(worker, dict(env, AB_WORKER_LISTEN=f"127.0.0.1:{ports[n]}"),
                                    work / f"worker-{n}.log"))
        wait_for(lambda: sql("SELECT count(*) FROM scan_workers WHERE claiming_until>now()"), str(n+1), timeout=20)

    def count(condition="true"):
        return int(sql("SELECT count(*) FROM scan_jobs WHERE automatic AND " + condition))

    def settled(n):
        wait_for(lambda: count("state='succeeded'"), n, timeout=20)
        assert count("state='failed'") == 0
        return request(jobs + "?state=succeeded")["items"][0]

    def watched():
        data = metrics.raw("/metrics")[0]
        return int(float(re.search(rb'ab_scan_events_total\{event="watch_directory"\} (\S+)', data)[1]))

    with server(work, env) as client:
        token = client.login("manager", password)
        reader = client.login("listener", password)
        metrics = Client(ports[0])

        def request(path, **kwargs):
            return client.request(path, token, **kwargs)

        def manual():
            job = request(jobs, body=dict(type="scan", mode="incremental", library_id=library),
                          status=202)["job_id"]
            wait_for(lambda: request(f"{jobs}/{job}")["state"], "succeeded", timeout=20)
            return job

        current = request(policy)
        assert current["revision"] == 1 and current["debounce_seconds"] == 60 and current["enabled"]
        assert current["reconcile_seconds"] is None and current["local_scans"]
        body = dict(revision=1, enabled=True, debounce_seconds=1, local_scans=True, reconcile_seconds=3600)
        client.request(policy, reader, status=403)
        client.request(policy, reader, method="PUT", body=body, status=403)
        for value in (dict(debounce_seconds=0), dict(reconcile_seconds=86401)):
            request(policy, method="PUT", body=body | value, status=422)
        saved = request(policy, method="PUT", body=body)
        assert saved["revision"] == 2
        request(policy, method="PUT", body=body, status=409)
        body["revision"] = 2
        assert request(policy, method="PUT", body=body)["revision"] == 2
        assert sql("SELECT count(*) FROM account_events WHERE action='scan_automation_changed'") == "1"

        with ExitStack() as stack:
            start(stack, 0)
            start(stack, 1)
            manual()
            baseline = sql("SELECT reconciled_at FROM library_roots")
            assert request(policy)["worker_interval_seconds"] == 3600
            registrations = watched()
            new = root / "新作者" / "多碟书" / "CD 1"
            new.mkdir(parents=True)
            (new / "01.mp3").write_bytes(audio)
            # Duplicate notifications, staging folders and atomic renames.
            # The busy book must not keep the other new book from publishing.
            for n in range(15):
                stage = book / f".openlist-upload-{n}"
                stage.mkdir()
                (stage / "upload").write_bytes(audio)
                (stage / "upload").replace(book / "02.mp3")
                stage.rmdir()
                time.sleep(.22)
            assert count() == 1, sql("SELECT state,local_paths,error_code FROM scan_jobs WHERE automatic")
            one = settled(1)
            assert one["local_count"] == 1 and one["scan_counts"]["enumerated"] == 1, one
            assert sql("SELECT count(*) FROM scan_locations WHERE relative_path='新作者/多碟书'") == "1"
            assert request(overview)["scan_roots"]["waiting"] == 1
            assert request(overview + "/attention?kind=waiting")[0]["library_id"] == library
            assert request(root_url)["items"][0]["pending"]["pending_paths"] == 1
            two = settled(2)
            assert two["scan_counts"]["enumerated"] == 2 and two["local_count"] == 1, two
            assert sql("SELECT reconciled_at FROM library_roots") == baseline
            assert sql("SELECT count(*) FROM scan_locations WHERE state='missing'") == "0"
            assert watched() == registrations + 3
            print("Per-book debounce, nested arrival, disc ownership and two-worker coalescing passed", flush=True)

            # A write during a slow probe invalidates publication. Preserve the
            # prior version and keep the next check outside the active queue.
            before = sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册'")
            gate.touch()
            (book / "03.mp3").write_bytes(audio)
            wait_for(entered.exists, True)
            (book / "04.mp3").write_bytes(audio)
            gate.unlink()
            wait_for(lambda: count("state='deferred'"), 1)
            assert sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册'") == before
            deferred = request(jobs + "?state=deferred")["items"][0]
            assert deferred["newest_error_code"] == "SCAN_SOURCE_CHANGED"
            assert request(jobs + "/" + deferred["job_id"] + "/attempts")["items"][0]["outcome"] == "deferred"
            assert request(root_url)["items"][0]["pending"]["deferrals"] == 1
            assert not any(q["state"] == "failed" for q in request(overview)["queues"])
            assert settled(3)["scan_counts"]["enumerated"] == 4
            assert watched() == registrations + 3, "ordinary file events rewalked the tree"
            print("Mid-probe change deferred, intact old version, successful catch-up and unchanged watches passed", flush=True)

            # Pausing dispatch must not stop manual scans or erase durable hints.
            body.update(enabled=False)
            body["revision"] = request(policy, method="PUT", body=body)["revision"]
            (book / "05.mp3").write_bytes(audio)
            wait_for(lambda: sql("SELECT count(*) FROM scan_changes"), "1")
            time.sleep(1.3)
            assert count() == 4 and not request(root_url)["automatic"]
            manual()
            assert sql("SELECT count(*) FROM scan_changes") == "0"
            (root / "根目录.mp3").write_bytes(audio)
            wait_for(lambda: sql("SELECT count(*) FROM scan_changes"), "1")
            metrics.http.close()
        with ExitStack() as stack:
            start(stack, 0)
            body.update(enabled=True)
            body["revision"] = request(policy, method="PUT", body=body)["revision"]
            assert settled(4)["scan_counts"]["enumerated"] == 1
            assert sql("SELECT count(*) FROM scan_locations WHERE state='available'") == "4"

            # A structural deletion needs whole-root coverage. Recover only
            # prior automatic interruptions with no unrelated file faults.
            tracked = []
            for automatic, code in ((True, "COVERAGE_INTERRUPTED"), (False, "COVERAGE_INTERRUPTED"),
                                    (True, "SCAN_DIRECTORY_UNREADABLE")):
                old = sql(f"""
                  WITH j AS (INSERT INTO scan_jobs(library_id,mode,automatic,state,error_code,generation,ended_at)
                     VALUES('{library}','incremental',{automatic},'failed','{code}',1,now()) RETURNING *),
                  a AS (INSERT INTO scan_attempts(job_id,generation,ready_at,started_at,ended_at,outcome,error_code)
                     SELECT job_id,1,now(),now(),now(),'failed',error_code FROM j RETURNING job_id)
                  INSERT INTO scan_runs(job_id,root_id,generation,state,execution_generation)
                     SELECT job_id,'{rid}',{1000+len(tracked)},'interrupted',1 FROM a RETURNING job_id""")
                tracked.append(old)
            sql("UPDATE library_roots SET generation=1003,scan_coverage='interrupted'")
            (book / "06.mp3").write_bytes(audio)
            wait_for(lambda: count("state='succeeded'"), 5)
            assert len(request(jobs + "?state=failed")["items"]) == 3
            assert request(overview)["scan_roots"]["interrupted"] == 1
            (root / "根目录.mp3").unlink()
            wait_for(lambda: count("state='succeeded'"), 6, timeout=20)
            assert request(overview)["scan_roots"]["interrupted"] == 0
            restored = request(jobs + "/" + tracked[0])
            assert restored["reconciled_by"] and restored["state"] == "failed"
            assert {j["job_id"] for j in request(jobs+"?state=failed")["items"]} == set(tracked[1:])
            assert sql("SELECT relative_path FROM scan_locations WHERE state='missing'") == "根目录.mp3"
            wait_for(lambda: request(policy)["cleanup"]["pending_runs"], 0, timeout=15)
            assert sql("SELECT count(*) FROM scan_inventory_tracks") == "0"
            assert sql("SELECT count(*) FROM scan_file_cache") != "0"
            print("Admin policy, manual bypass, restart, scoped recovery, deletion and cleanup passed", flush=True)

            # Even an overdue periodic pass must skip a busy book, allow
            # unrelated work and leave its old version available until quiet.
            original = sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册'")
            sql("UPDATE scan_automation SET debounce_seconds=4")
            (book / "07.mp3").write_bytes(audio)
            wait_for(lambda: sql("SELECT count(*) FROM scan_changes"), "1")
            sql("BEGIN; UPDATE scan_changes SET first_seen=now()-interval '2 hours'; "
                "UPDATE library_roots SET reconciled_at=now()-interval '2 hours'; COMMIT")
            wait_for(lambda: count("state='deferred'"), 2)
            assert sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册'") == original
            assert sql("SELECT state FROM scan_locations WHERE relative_path='作者/第一册'") == "available"
            assert sql("SELECT count(*) FROM scan_changes") == "2"
            assert sql("SELECT count(*) FROM scan_locations WHERE state='missing'") == "1"
            wait_for(lambda: count("state='succeeded'"), 7, timeout=15)
            assert sql("SELECT jsonb_array_length(files) FROM scan_locations WHERE relative_path='作者/第一册'") == "7"
            assert sql("SELECT count(*) FROM scan_changes") == "0"
            assert count("state='failed'") == 2
            print("Overdue reconciliation skipped the active book without losing its pending change", flush=True)

            # Hidden staging and unsupported extensions never cause an import.
            sql("UPDATE scan_automation SET debounce_seconds=1")
            stage = other / ".temporary"
            stage.mkdir()
            (stage / "track.mp3").write_bytes(audio)
            (other / "01.partial").write_bytes(audio)
            (other / ".DS_Store").touch()
            time.sleep(1.7)
            assert sql("SELECT count(*) FROM scan_changes") == "0"
            assert count("state='succeeded'") == 7
            # Suppression and re-enabling also affect nested notification paths.
            ignored = root / "新作者"
            (ignored / ".ignore").touch()
            wait_for(lambda: count("state='succeeded'"), 8)
            assert sql("SELECT state FROM scan_locations WHERE relative_path='新作者/多碟书'") == "missing"
            (new / "02.mp3").write_bytes(audio)
            time.sleep(1.7)
            assert sql("SELECT count(*) FROM scan_changes") == "0"
            (ignored / ".ignore").unlink()
            wait_for(lambda: count("state='succeeded'"), 9)
            assert sql("SELECT state FROM scan_locations WHERE relative_path='新作者/多碟书'") == "available"
            (new / "03.mp3").write_bytes(audio)
            wait_for(lambda: count("state='succeeded'"), 10)
            assert request(jobs + "?state=succeeded")["items"][0]["scan_counts"]["enumerated"] == 3
            print("Hidden uploads and ignore-marker removal restored descendant watches", flush=True)

            # A flood of hidden staging files should never force a full
            # registration pass or displace a real directory arrival.
            start_count = count("state='succeeded'")
            registered = watched()
            volume = root / "突发" / "补扫"
            volume.mkdir(parents=True)
            noise = other / ".flood"
            for _ in range(1800):
                noise.touch()
            (volume / "01.mp3").write_bytes(audio)
            wait_for(lambda: sql("SELECT state FROM scan_locations WHERE relative_path='突发/补扫'"), "available", timeout=25)
            wait_for(lambda: count("state='succeeded'"), start_count + 1)
            time.sleep(1.6)
            assert count("state='succeeded'") == start_count + 1
            assert sql("SELECT count(*) FROM scan_changes") == "0"
            assert count("state='failed'") == 2
            assert watched() == registered + 2
            assert request(jobs + "?state=succeeded")["items"][0]["local_count"] == 1
            # Repeated real writes should not overflow a queue of raw events.
            registered = watched()
            for _ in range(2100):
                (volume / "01.mp3").touch()
            wait_for(lambda: count("state='succeeded'"), start_count + 2, timeout=15)
            assert watched() == registered
            latest = request(jobs + "?state=succeeded")["items"][0]
            assert latest["local_count"] == 1 and latest["scan_counts"]["enumerated"] == 1
            print("Burst notifications coalesced and caught a new subtree", flush=True)

            # Opting out of scoped dispatch takes effect without a restart.
            body.update(local_scans=False)
            body["revision"] = request(policy, method="PUT", body=body)["revision"]
            (book / "08.mp3").write_bytes(audio)
            wait_for(lambda: count("state='succeeded'"), start_count+3)
            full = request(jobs + "?state=succeeded")["items"][0]
            assert "local_count" not in full and full["scan_counts"]["enumerated"] == 24, full
            assert count("state='failed'") == 2
            print("Live switch to whole-root scans passed", flush=True)

        # Limit watches to the root. A change inside an already-open file
        # cannot be caught by a directory stamp or a descendant notification.
        # Probe revalidation alone must defer and retain the old publication.
        entered.unlink(missing_ok=True)
        gate.touch()
        sql("UPDATE scan_automation SET local_scans=true,debounce_seconds=2")
        saved_version = sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册'")
        track = book / "09.mp3"
        track.write_bytes(audio)
        with process(worker, dict(env, AB_SCAN_WATCH_DIRS="1", AB_WORKER_LISTEN="127.0.0.1:0"),
                     work / "root-only.log"):
            wait_for(lambda: sql("SELECT count(*) FROM scan_workers WHERE claiming_until>now()"), "1")
            job = sql(f"""INSERT INTO scan_jobs(library_id,mode,automatic,target_root_id,local_paths)
                          VALUES('{library}','incremental',true,'{rid}',ARRAY['作者/第一册']) RETURNING job_id""")
            wait_for(entered.exists, True)
            before = book.stat().st_mtime_ns
            track.write_bytes(audio)
            assert book.stat().st_mtime_ns == before
            gate.unlink()
            wait_for(lambda: request(f"{jobs}/{job}")["state"], "deferred")
            assert sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册'") == saved_version
            assert sql("SELECT count(*) FROM scan_changes WHERE deferrals=1") == "1"
            wait_for(lambda: sql("SELECT jsonb_array_length(files) FROM scan_locations WHERE relative_path='作者/第一册'"), "9")
            print("In-place edit without a watcher deferred safely and recovered", flush=True)

        # A root process can bypass mode bits, so run this case with an
        # ordinary account. A producer can make the entire tree readable
        # by changing permissions, without touching another media file.
        if os.geteuid() != 0:
            with ExitStack() as stack:
                start(stack, 0)
                private = work / "private"
                private.mkdir()
                (private / "01.mp3").write_bytes(audio)
                failed = count("state='failed' AND error_code='SCAN_DIRECTORY_UNREADABLE'")
                # Changing the parent needs write permission on the moved
                # directory itself. Keep it movable but not enumerable.
                private.chmod(0o300)
                private = private.rename(root / "受限目录")
                try:
                    wait_for(lambda: count("state='failed' AND error_code='SCAN_DIRECTORY_UNREADABLE'"),
                             failed + 1, timeout=15)
                finally:
                    private.chmod(0o700)
                def tracks():
                    return sql("SELECT jsonb_array_length(files) FROM scan_locations "
                               "WHERE relative_path='受限目录' AND state='available'")
                wait_for(tracks, "1", timeout=15)
                (private / "02.mp3").write_bytes(audio)
                wait_for(tracks, "2", timeout=15)
                assert count("state='failed' AND error_code='SCAN_DIRECTORY_UNREADABLE'") == failed + 1
                print("Private directory reported, watched after chmod and updated on subsequent writes", flush=True)

        # Reproduce a restart while another book is being uploaded. A
        # settled book copied during downtime has no watch event. The busy
        # branch alone would exceed this worker's entire enumeration quota.
        arrived = root / "新作者" / "停机期间传完"
        arrived.mkdir()
        (arrived / "01.mp3").write_bytes(audio)
        busy = book / "CD 3"
        busy.mkdir()
        for n in range(512):
            (busy / f"{n}.mp3").write_bytes(audio)
        stable_version = sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册'")
        sql(f"""
            UPDATE scan_automation SET enabled=true,debounce_seconds=60,reconcile_seconds=900;
            UPDATE library_roots SET reconciled_at=now()-interval '2 hours';
            INSERT INTO scan_changes(root_id,path,path_hash)
            VALUES ('{rid}','作者/第一册',sha256(convert_to('作者/第一册','UTF8')))
            ON CONFLICT (root_id,path_hash) DO UPDATE SET changed_at=now();
        """)
        deferred = count("state='deferred'")
        failed = count("state='failed'")
        env["AB_SCAN_MAX_ENTRIES"] = "128"
        with ExitStack() as stack:
            start(stack, 0)
            wait_for(lambda: count("state='deferred'"), deferred + 1, timeout=20)
            assert count("state='failed'") == failed
            assert sql("SELECT state FROM scan_locations WHERE relative_path='新作者/停机期间传完'") == "available"
            assert sql("SELECT version_id FROM scan_locations WHERE relative_path='作者/第一册' "
                       "AND state='available'") == stable_version
            assert sql("SELECT count(*) FROM scan_locations WHERE state='missing'") == "1"
            assert sql("SELECT count(*) FROM scan_changes WHERE path IN ('作者/第一册','')") == "2"
            print("Restart catch-up published an unobserved book while skipping a branch above the entry limit", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-automation-") as directory:
        work = Path(directory)
        with cluster(work) as config:
            check(work, *config)
