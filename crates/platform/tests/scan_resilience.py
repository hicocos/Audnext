"""Exercise cancellation, worker replacement and per-file recovery on real parallel probes."""
from pathlib import Path
import secrets
import shlex
import tempfile
import uuid

from backend_support import BIN, FFMPEG, FFPROBE, cluster, process, run, server, wait_for


def check(work, env, sql):
    root = work / "library"
    book = root / "作者" / "长篇"
    book.mkdir(parents=True)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    password = secrets.token_urlsafe(24)
    api, worker = BIN / "audiobook-api", BIN / "audiobook-worker"
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=password)
    library = run(api, "add-library", "operator", "测试", root, env=env).splitlines()[-1]
    root_id = sql("SELECT root_id FROM library_roots")
    sample = work / "test.mp3"
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=duration=1", "-c:a", "libmp3lame", sample)
    audio = sample.read_bytes()
    for i in range(1, 10):
        (book / f"第{i}集.mp3").write_bytes(audio)
    # The probe gate allows cancellation and worker exit with all lanes busy.
    gate, pids, wrapper = work / "hold", work / "pids", work / "probe"
    gate.touch()
    pids.touch()
    wrapper.write_text(f"""#!/bin/sh
echo $$ >> {shlex.quote(str(pids))}
while test -f {shlex.quote(str(gate))}; do sleep .05; done
exec {shlex.quote(FFPROBE)} "$@"
""")
    wrapper.chmod(0o700)
    env.update(AB_WORKER_LISTEN="127.0.0.1:0", AB_WORKER_PROBE_MS="100",
               AB_SCAN_RECONCILE_SECONDS="0", AB_SCAN_RETRY_BASE_MS="100",
               AB_SCAN_LEASE_MS="3000", AB_SCAN_PARALLELISM="4",
               AB_FFPROBE=str(wrapper), AB_SCAN_STABLE_MS="0", AB_MEDIA_DIR=str(work / "media"))
    jobs = "/api/v1/jobs"

    def live_probes():
        return sum(Path("/proc", pid).exists() for pid in pids.read_text().splitlines())

    def settled(job, state):
        wait_for(lambda: sql(f"SELECT state FROM scan_jobs WHERE job_id='{job}'"), state, timeout=30)
        wait_for(live_probes, 0)
        assert sql(f"SELECT count(*) FROM scan_attempts WHERE job_id='{job}' AND reaped_at IS NULL") == "0"
        assert not [p for p in (work / "media" / "tracks").iterdir() if not p.name.startswith(".")]
        return client.request(f"{jobs}/{job}", token)["scan_counts"]

    with server(work, env) as client:
        token = client.login("operator", password)
        body = dict(type="scan", library_id=library, root_id=root_id, mode="full")
        with process(worker, env, work / "first-worker.log") as first:
            headers = {"Idempotency-Key": str(uuid.uuid4())}
            submitted = client.request(jobs, token, body=body, headers=headers, status=202)
            assert client.request(jobs, token, body=body, headers=headers, status=202) == submitted
            job = submitted["job_id"]
            wait_for(live_probes, 4)
            client.request(f"{jobs}/{job}/cancel", token, method="POST")
            settled(job, "cancelled")
            assert sql("SELECT count(*) FROM media_tracks") == "0"
            retry = client.request(f"{jobs}/{job}/retry", token, body={}, status=202)
            assert retry["retry_of_job_id"] == job
            wait_for(live_probes, 4)
            first.kill()
            first.wait(timeout=5)
            wait_for(live_probes, 0)
            assert sql("SELECT count(*) FROM media_tracks") == "0"
        gate.unlink()
        with process(worker, env, work / "second-worker.log"):
            job = retry["job_id"]
            recovered = settled(job, "succeeded")
            assert recovered["books"] == dict(available=1, pending=0, invalid=0), recovered
            assert sql(f"SELECT generation FROM scan_jobs WHERE job_id='{job}'") == "2"
            assert sql("SELECT count(*) FROM media_source_tracks") == "9"
            assert sql("SELECT count(*) FROM catalog_items") == "1"
            item = sql("SELECT item_id FROM catalog_items")
            print("Cancelled four active probes, retried and recovered a lost worker without duplicate books")

            def scan():
                job = client.request(jobs, token, body=body, status=202)["job_id"]
                return job, settled(job, "succeeded")

            # A bad book must not hide a healthy one or count as a successful import.
            bad = root / "第二位作者" / "待修复"
            bad.mkdir(parents=True)
            broken = bad / "第1集.mp3"
            broken.write_bytes(b"not audio")
            (bad / "第2集.mp3").write_bytes(audio)
            (bad / "链接.mp3").symlink_to(sample)
            (root / ".hidden.mp3").write_bytes(audio)
            job, partial = scan()
            assert partial["enumerated"] == 11, partial
            assert partial["books"] == dict(available=1, pending=0, invalid=1), partial
            assert sql(f"SELECT count(*) FROM scan_run_files WHERE job_id='{job}' AND state='invalid'") == "1"
            assert sql("SELECT count(*) FROM media_source_tracks") == "9"
            assert sql(f"SELECT availability FROM catalog_items WHERE item_id='{item}'") == "available"
            _, repeat = scan()
            assert repeat["probe_calls"] == 0 and repeat["cache_hits"] == 11, repeat
            automatic = sql(f"INSERT INTO scan_jobs(library_id,mode,automatic) VALUES('{library}','incremental',true) RETURNING job_id")
            assert settled(automatic, "succeeded")["books"]["invalid"] == 1
            page = client.request(jobs + "?hide_unchanged=true", token)
            assert any(j["job_id"] == automatic and j["scan_counts"]["books"]["invalid"] == 1 for j in page["items"])
            broken.write_bytes(audio)
            job, repaired = scan()
            assert repaired["probe_calls"] == 1 and repaired["cache_hits"] == 10, repaired
            assert repaired["books"] == dict(available=2, pending=0, invalid=0), repaired
            assert sql(f"SELECT count(*) FROM scan_run_files WHERE job_id='{job}'") == "0"
            assert sql("SELECT count(*) FROM media_source_tracks") == "11"
            assert sql("SELECT count(*) FROM media_contents WHERE snapshot_installed") == "0"
            print("Healthy books, corrupt track diagnostics, hidden files, external links, warm repeat and repair passed")

        # Idle watchers must pick up files inside an existing book, even
        # after a fully cached refresh and with a long periodic interval.
        sql("UPDATE library_roots SET reconciled_at=clock_timestamp(); UPDATE scan_automation SET debounce_seconds=1")
        with process(worker, dict(env, AB_SCAN_RECONCILE_SECONDS="3600"), work / "watch-worker.log"):
            wait_for(lambda: sql("SELECT count(*) FROM scan_workers WHERE claiming_until>now()"), "1")
            def added():
                path = book / "第10集.mp3"
                if not path.exists():
                    path.write_bytes(audio)
                return sql(f"SELECT count(*) FROM scan_jobs WHERE automatic AND job_id<>'{automatic}' AND state='succeeded'")
            wait_for(added, "1", timeout=20)
            assert sql("SELECT count(*) FROM media_source_tracks s JOIN catalog_items c USING(version_id)") == "12"
            assert sql("SELECT count(*) FROM media_contents WHERE snapshot_installed") == "0"
            print("Filesystem notification detected a new episode and preserved original-only storage")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-resilience-") as directory:
        work = Path(directory)
        with cluster(work) as config:
            check(work, *config)
