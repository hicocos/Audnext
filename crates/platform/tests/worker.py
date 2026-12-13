"""Exercise scheduler contention, readiness, lease recovery and graceful drain."""
from contextlib import ExitStack
from pathlib import Path
import secrets
import sys
import tempfile
import time
import uuid

from backend_support import BIN, FFMPEG, FFPROBE, Client, cluster, free_port, process, run, wait_for


def check(work, env, sql):
    for folder in ("covers", "tracks"):
        (work / "media" / folder).mkdir(parents=True)
    env.update(AB_WORKER_PROBE_MS="100", AB_WORKER_BACKOFF_MAX_MS="200", AB_SCAN_STABLE_MS="0",
               AB_WORKER_DB_CONNECTIONS="1", AB_WORKER_INSTANCES="2", AB_MEDIA_DIR=str(work / "media"),
               AB_SCAN_RECONCILE_SECONDS="10", AB_TRANSCODE_RETRY_MS="100")
    api = BIN / "audiobook-api"
    root = work / "library"
    root.mkdir()
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=duration=0.4", "-c:a", "libmp3lame", root / "1.mp3")
    gate, entered, probe = work / "block", work / "entered", work / "probe"
    probe.write_text(f"""#!{sys.executable}
import os, sys, time
from pathlib import Path
if Path({str(gate)!r}).exists():
    Path({str(entered)!r}).touch()
    time.sleep(8)
os.execv({FFPROBE!r}, [{FFPROBE!r}, *sys.argv[1:]])
""")
    probe.chmod(0o700)
    env.update(AB_FFPROBE=str(probe), AB_FFMPEG=FFMPEG, AB_SCAN_LEASE_MS="2000")
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=secrets.token_urlsafe(24))
    library = run(api, "add-library", "operator", "Scheduler", root, env=env).splitlines()[-1]
    sql("UPDATE operations_queue SET paused=true")
    first = sql(f"INSERT INTO scan_jobs(library_id,mode) VALUES('{library}','full') RETURNING job_id")
    cleanup = sql("INSERT INTO scan_jobs(kind,mode) VALUES('cleanup','derived_cache') RETURNING job_id")
    sql("""
        WITH abandoned AS (
            INSERT INTO scan_jobs(kind,mode,state,generation,slot,worker_id,lease_until,heartbeat_at,started_at)
            VALUES('cleanup','orphan_attempts','running',1,65,gen_random_uuid(),
                   now()-interval '1 second',now()-interval '2 seconds',now()-interval '3 seconds')
            RETURNING *
        ) INSERT INTO scan_attempts(job_id,generation,slot,worker_id,ready_at,started_at,heartbeat_at,lease_until)
          SELECT job_id,generation,slot,worker_id,available_at,started_at,heartbeat_at,lease_until FROM abandoned;
    """)
    children = []
    with ExitStack() as stack:
        clients = []
        for n in range(2):
            port = free_port()
            child = stack.enter_context(process(BIN / "audiobook-worker",
                dict(env, AB_WORKER_LISTEN=f"127.0.0.1:{port}"), work / f"worker-{n}.log"))
            children.append(child)
            client = Client(port)
            clients.append(client)
            stack.callback(client.http.close)
            wait_for(lambda: sql("SELECT count(*) FROM scan_workers WHERE claiming_until>now()"), str(n+1))
            assert client.request("/readyz")["status"] == "ready"
        wait_for(lambda: sql("SELECT state FROM scan_jobs WHERE mode='orphan_attempts'"), "retry_wait")
        time.sleep(.35)
        assert sql(f"SELECT count(*) FROM scan_attempts WHERE job_id IN ('{first}','{cleanup}')") == "0"
        sql("UPDATE operations_queue SET paused=false")
        wait_for(lambda: sql("SELECT count(*) FROM scan_jobs WHERE state='succeeded'"), "3")
        assert sql("SELECT string_agg(outcome,',' ORDER BY scan_attempts.generation) FROM scan_attempts "
                   "JOIN scan_jobs USING(job_id) WHERE mode='orphan_attempts'") == "expired,succeeded"
        assert sql(f"SELECT count(*) FROM scan_attempts WHERE job_id IN ('{first}','{cleanup}')") == "2"
        # Storage mismatch must suspend both consumers, and recover after correction.
        original = sql("SELECT storage_id FROM scan_limits")
        sql("UPDATE scan_limits SET storage_id=gen_random_uuid()")
        wait_for(lambda: sql("SELECT count(*) FROM scan_workers"), "0")
        for client in clients:
            assert client.request("/readyz", status=503)["code"] == "TEMPORARY_UNAVAILABLE"
        # A media outage alone should not stall account-only work.
        export = "INSERT INTO account_exports(user_id,export_id) SELECT user_id,gen_random_uuid() FROM users"
        completed = "SELECT count(*) FROM account_exports WHERE size_bytes>0"
        sql(export)
        wait_for(lambda: sql(completed), "1")
        sql("UPDATE library_roots SET reconciled_at=now()-interval '1 hour'")
        sql(f"UPDATE scan_limits SET storage_id='{uuid.UUID(original)}'")
        wait_for(lambda: sql("SELECT count(*) FROM scan_jobs WHERE automatic AND state='succeeded'"), "1")
        # A failed role/ledger check must also pause account maintenance.
        sql("REVOKE SELECT ON scan_limits FROM ab_worker")
        wait_for(lambda: sql("SELECT count(*) FROM scan_workers"), "0")
        sql("DELETE FROM account_exports;" + export)
        time.sleep(2.2)
        assert sql(completed) == "0"
        sql("GRANT SELECT ON scan_limits TO ab_worker")
        wait_for(lambda: sql(completed), "1")
        wait_for(lambda: sql("SELECT count(*) FROM scan_workers WHERE claiming_until>now()"), "2")
        # An active scan must notice a different volume at the same path.
        # Do not settle its slot against the replacement's supervisor state.
        marker = work / "media/tracks/.probe-slots/id"
        assert marker.read_text() == original
        gate.touch()
        job = sql(f"""DELETE FROM scan_file_cache;
                      UPDATE library_roots SET reconciled_at=now();
                      INSERT INTO scan_jobs(library_id,mode) VALUES('{library}','full') RETURNING job_id""")
        wait_for(entered.exists, True)
        marker.write_text(str(uuid.uuid4()))
        wait_for(lambda: sql("SELECT count(*) FROM scan_workers"), "0", timeout=4)
        assert sql(f"SELECT state FROM scan_jobs WHERE job_id='{job}'") == "running"
        for client in clients:
            client.request("/readyz", status=503)
        gate.unlink()
        marker.write_text(original)
        wait_for(lambda: sql(f"SELECT state FROM scan_jobs WHERE job_id='{job}'"), "succeeded")
        assert sql(f"SELECT string_agg(outcome,',' ORDER BY generation) FROM scan_attempts "
                   f"WHERE job_id='{job}'") == "expired,succeeded"
        for client in clients:
            assert client.request("/readyz")["status"] == "ready"
            metrics, _ = client.raw("/metrics")
            assert b"ab_pg_connection_limit 1" in metrics
    assert all(c.returncode == 0 for c in children)
    assert sql("SELECT count(*) FROM scan_workers") == "0"
    assert sql("SELECT count(*) FROM scan_jobs WHERE slot IS NOT NULL") == "0"
    for n in range(2):
        log = (work / f"worker-{n}.log").read_text()
        assert '"event":"drained"' in log and "drain_deadline_reached" not in log
    print("Worker contention, leases, storage and grant recovery, account exports, automatic scans and drain passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-worker-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings)
