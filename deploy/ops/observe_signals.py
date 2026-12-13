"""Join the native request counters to the independent reader observation."""
from collections import deque
import json
from pathlib import Path

from observe_probe import BOOT_ID, FAILURES, LOCAL_FAILURES, MAX_REPORT, REQUEST_ID, bounded_int, read_regular

WINDOW_S = 30


class UserPathSignals:
    def __init__(self, config):
        self.path = Path(config["probe_result_file"])
        if not self.path.is_absolute():
            raise ValueError("expected an absolute probe_result_file")
        self.max_age = bounded_int(config.get("probe_max_age_s", 40), 10, 620)
        self.boot = BOOT_ID.read_text().strip()
        self.windows = deque(maxlen=32)
        self.previous = None

    def read(self, now):
        try:
            probe = json.loads(read_regular(self.path, MAX_REPORT))
            started, done = probe["at_ns"], probe["done_ns"]
            if (probe["boot_id"] != self.boot or type(started) is not int or type(done) is not int
                    or not 0 < started <= done <= (now + 1) * 1e9
                    or done - started > 15_000_000_000 or type(probe["steps"]) is not dict):
                return None, "invalid_result"
            age = now - done / 1e9
            if age < -1 or age > self.max_age:
                return None, "stale_result"
            if probe["outcome"] == "ok" and "failure" not in probe:
                return probe, None
            if probe["outcome"] == "failed" and probe["failure"] in FAILURES:
                if probe["failure"] == "login_backoff" and not isinstance(probe.get("backoff_cause"), str):
                    return None, "invalid_result"
                return probe, None
        except FileNotFoundError:
            return None, "missing_result"
        except (OSError, ValueError, TypeError, KeyError, RecursionError):
            pass
        return None, "invalid_result"

    def update(self, sample, outcomes):
        now = sample["at_s"] + sample["duration_s"]
        log = sample["logs"]
        api = log["api_outcomes"]
        api_ok = api is not None and "api" not in log["truncated"]
        edge_ok = log["site_rejected"] is not None and "edge" not in log["truncated"]
        window_ok = api_ok and edge_ok and self.previous is not None and now - self.previous <= WINDOW_S
        self.previous = now
        if not window_ok:
            self.windows.clear()
        else:
            self.windows.append((now, log["site_rejected"] + api.get("shared_admission", 0),
                                 sum(log["edge_status"].values()), outcomes.copy()))
        while self.windows and now - self.windows[0][0] >= WINDOW_S:
            self.windows.popleft()

        probe, issue = self.read(now)
        status = {"outcome": "unknown", "cause": issue}
        failure, evidence = None, None
        if probe is not None:
            failure = probe.get("failure")
            last_stage, step = next(reversed(probe["steps"].items()), (None, {}))
            request_id = step.get("request_id") if isinstance(step, dict) else None
            if isinstance(request_id, str) and REQUEST_ID.fullmatch(request_id):
                evidence = next((records[request_id] for *_, records in reversed(self.windows)
                                 if request_id in records), outcomes.get(request_id))
                status["request_id"] = request_id
            if last_stage in ("tls", "login", "refresh", "authorization", "catalog", "detail", "media"):
                status["stage"] = last_stage
            status.update(outcome=probe["outcome"], cause=evidence or failure,
                          at_ns=probe["at_ns"], age_s=round(now - probe["done_ns"] / 1e9, 3))
            if failure == "upstream" and not sample["signals"]["pg_up"]:
                status["cause"] = "database_observation_failed"
            certificate = probe.get("certificate_seconds")
            sample["signals"]["certificate_seconds"] = (
                certificate if type(certificate) is int and 0 <= certificate <= 315_576_000 else None)

        rejects = sum(window[1] for window in self.windows)
        observed = sum(window[2] for window in self.windows)
        broad = None
        if not window_ok:
            attribution = "admission_sources_unavailable"
        elif evidence == "shared_admission":
            broad = int(rejects >= 3 and observed > 0 and rejects / observed >= .01)
            attribution = "shared_admission" if broad else "below_aggregate_threshold"
        elif probe is not None and failure is None:
            broad = 0
            attribution = "healthy_probe"
        else:
            attribution = status["cause"]

        local_failure = failure in LOCAL_FAILURES or evidence in ("source_limit", "account_limit")
        if failure == "login_backoff":
            local_failure = probe.get("backoff_cause") in LOCAL_FAILURES
        path_ok = None
        if probe is not None and failure is None:
            path_ok = 1
        elif evidence == "shared_admission" or (probe is not None and not local_failure
                and failure not in ("login_backoff", "media", "transcode")):
            path_ok = 0
        media = None
        if status["cause"] == "media" or api_ok and api.get("media", 0) > 0:
            media = 1
        elif probe is not None and failure is None and (api is None or api_ok):
            media = 0
        transcode = 1 if status["cause"] == "transcode" else api.get("transcode", 0) if api_ok else None
        sample["signals"].update(user_path_ok=path_ok, probe_unavailable=int(probe is None or
                                 local_failure and evidence != "shared_admission"), site_impact=broad,
                                 media_unavailable=media, transcode_rejections=transcode)
        sample["probe"] = status
        sample["site_admission"] = {"window_s": WINDOW_S, "shared_rejections": rejects,
                                    "observed_edge_responses": observed, "attribution": attribution}
