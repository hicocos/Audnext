"""A successful retry resolves only its own failures, without deleting evidence."""
from pathlib import Path
import secrets
import tempfile
import uuid
from urllib.parse import urlencode

from backend_support import BIN, FFMPEG, cluster, process, run, server, wait_for


def check(work, env, sql):
    root = work / "library"
    root.mkdir()
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=duration=0.5", root / "one.mp3")
    password = secrets.token_urlsafe(24)
    api, worker = BIN / "audiobook-api", BIN / "audiobook-worker"
    run(api, "bootstrap-user", "manager", "--operator", env=env, input=password)
    library = run(api, "add-library", "manager", "书库", root, env=env).splitlines()[-1]
    env.update(AB_WORKER_LISTEN="127.0.0.1:0", AB_WORKER_PROBE_MS="100",
               AB_SCAN_RECONCILE_SECONDS="0", AB_SCAN_STABLE_MS="0", AB_MEDIA_DIR=str(work / "media"))
    jobs = "/api/v1/jobs"
    cleanup = jobs + "/history/cleanup"
    scope = dict(type="scan", state="failed", library_id=library, hide_unchanged=True)
    body = dict(type="scan", library_id=library, mode="full", root_id=sql("SELECT root_id FROM library_roots"))

    with server(work, env) as client:
        token = client.login("manager", password)

        def request(path, **kwargs):
            return client.request(path, token, **kwargs)

        def submit():
            return request(jobs, body=body, status=202)["job_id"]

        def retry(job, **kwargs):
            result = request(f"{jobs}/{job}/retry", body={}, status=202, **kwargs)
            assert result["retry_of_job_id"] == job
            return result["job_id"]

        def settled(job, state):
            wait_for(lambda: request(f"{jobs}/{job}")["state"], state)

        def failures(expected):
            path = jobs + "?state=failed&type=scan&hide_unchanged=true&library_id=" + library
            rows = request(path)["items"]
            assert [r["job_id"] for r in rows] == expected, rows
            cursor = ""
            for index, job in enumerate(expected, 1):
                page = request(path + "&include_total=true&limit=1" + cursor)
                assert page["total_pages"] == len(expected) and page["current_page"] == index
                assert page["items"][0]["job_id"] == job
                assert bool(page["next_cursor"]) == (index < len(expected))
                cursor = "&" + urlencode(dict(cursor=page["next_cursor"]))
            queues = request("/api/v1/admin/operations")["queues"]
            assert sum(q["count"] for q in queues if q["state"] == "failed") == len(expected)
            assert request(cleanup, body=scope)["count"] == len(expected)
            return rows

        with process(worker, dict(env, AB_SCAN_MAX_ENTRIES="1"), work / "limited.log"):
            unrelated = submit()
            settled(unrelated, "failed")
            original = submit()
            settled(original, "failed")
            second = retry(original)
            settled(second, "failed")
        expected = [second, original, unrelated]
        assert all(r["newest_error_code"] == "SCAN_ENTRY_LIMIT" for r in failures(expected))
        cancelled = retry(second)
        assert request(f"{jobs}/{cancelled}/cancel", method="POST")["state"] == "cancelled"
        assert all("retry" not in row for row in failures(expected))

        # A separate successful scan of the same root is not a retry.
        with process(worker, env, work / "normal.log"):
            settled(submit(), "succeeded")
        failures(expected)
        preview = request(cleanup, body=scope)
        # Older clients may already have submitted multiple retries of the
        # same failure. Each original should link to just the latest success.
        earlier = retry(original)
        headers = {"Idempotency-Key": str(uuid.uuid4())}
        success = retry(second, headers=headers)
        for row in failures(expected)[:2]:
            assert row["retry"] == dict(job_id=success, state="queued")
        with process(worker, env, work / "retry.log"):
            settled(earlier, "succeeded")
            settled(success, "succeeded")
        assert retry(second, headers=headers) == success
        failures([unrelated])
        request(cleanup, body=dict(scope, snapshot=preview["snapshot"]), status=409)
        assert request(jobs + "?state=failed&limit=1")["next_cursor"] is None
        assert [r["job_id"] for r in request(jobs + "?limit=1")["items"]] == [success]
        finished = request(jobs + "?state=succeeded")["items"]
        assert [r["job_id"] for r in finished if r["retry_of_job_id"]] == [success, earlier]
        for job in (original, second):
            detail = request(f"{jobs}/{job}")
            assert detail["state"] == "failed" and detail["newest_error_code"] == "SCAN_ENTRY_LIMIT"
            assert detail["retry"] == dict(job_id=success, state="succeeded")
            assert request(f"{jobs}/{job}/attempts")["items"][0]["outcome"] == "failed"
        assert request(f"{jobs}/{success}")["scan_counts"]["books"]["available"] == 1
        attempts = request(f"{jobs}/{success}/attempts?include_total=true")
        assert attempts["total_pages"] == attempts["current_page"] == 1
        roots = request(f"{jobs}/{success}/diagnostics")
        assert roots[0]["root_pages"] == 1 and roots[0]["file_pages"] == int(bool(roots[0]["files"]))
        assert sql("SELECT count(*) FROM hidden_job_records") == "0"
        request(f"{jobs}/{success}/history", method="DELETE", status=204)
        failures([unrelated])
        assert {r["job_id"] for r in request(jobs)["items"] if r["state"] == "failed"} == {unrelated}
        assert sql("SELECT count(*) FROM hidden_job_records") == "1"
    print("Retry chains, isolated failures, history filters, cleanup and dashboard counts passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-job-history-") as directory:
        work = Path(directory)
        with cluster(work) as config:
            check(work, *config)
