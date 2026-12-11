#!/usr/bin/env python3
"""Collect bounded local telemetry as JSONL and evaluate/replay alert rules."""
import argparse
from collections import Counter, OrderedDict
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import signal
import ssl
import stat
import subprocess
import threading
import time
import urllib.error
import urllib.request
from uuid import uuid4

PG_SQL = """SELECT json_build_object(
 'database',(SELECT row_to_json(d) FROM (SELECT numbackends,xact_commit,xact_rollback,blks_read,blks_hit,
  tup_inserted,tup_updated,tup_deleted,blk_read_time,blk_write_time,temp_bytes,deadlocks,stats_reset
  FROM pg_stat_database WHERE datname=current_database()) d),
 'lock_waiters',(SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock'),
 'oldest_lock_query_s',(SELECT coalesce(max(extract(epoch FROM clock_timestamp()-query_start)),0)
  FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock'),
 'activity',(SELECT coalesce(json_object_agg(label,n),'{}') FROM
  (SELECT coalesce(wait_event_type,state,'unknown') label,count(*) n FROM pg_stat_activity
   WHERE datname=current_database() AND pid<>pg_backend_pid() GROUP BY 1) a));"""
QUEUE_SQL = """SELECT json_build_object(
 'realtime_oldest_s',coalesce(max(extract(epoch FROM clock_timestamp()-available_at)) FILTER (WHERE kind='on_demand'),0),
 'scan_oldest_s',coalesce(max(extract(epoch FROM clock_timestamp()-available_at)) FILTER (WHERE kind='scan'),0))
 FROM scan_jobs WHERE state IN ('queued','retry_wait') AND available_at<=clock_timestamp();"""
READY_SERVICES = ("api", "worker")
PROCESS_GROUPS = ("api", "worker", "nginx", "postgres", "driver", "browser")
SHARED_ADMISSION = {"http_capacity", "queue_timeout"}
DATABASE_CAUSES = {"connection", "database", "pool_timeout", "lock_timeout", "statement_timeout",
                   "schema", "database_privileges"}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def fetch(url, context, token_file=None):
    headers = {}
    try:
        if token_file is not None:
            headers["Authorization"] = "Bearer " + Path(token_file).read_text().strip()
        req = urllib.request.Request(url, headers=headers)
        opener = urllib.request.build_opener(
            NoRedirect(), urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=context))
        with opener.open(req, timeout=1.5) as reply:
            return {"status": reply.status, "body": reply.read(2_000_000).decode()}
    except urllib.error.HTTPError as error:
        with error:
            return {"status": error.code}
    except (OSError, ValueError, http.client.HTTPException):
        return {"status": 0}


def pg_query(command, env, queue):
    def query(statement):
        return json.loads(subprocess.check_output([*command, "-XAtq", "-v", "ON_ERROR_STOP=1", "-c", statement],
                                                 env=env, stderr=subprocess.DEVNULL, timeout=2, text=True))
    try:
        data = query(PG_SQL)
    except (OSError, ValueError, subprocess.SubprocessError):
        return None
    if queue:
        try:
            data.update(query(QUEUE_SQL))
        except (OSError, ValueError, subprocess.SubprocessError):
            pass
    return data


def process_tree(pid):
    visited, samples, pending = set(), [], [pid]
    while pending:
        pid = pending.pop()
        if pid in visited:
            continue
        visited.add(pid)
        root = Path("/proc") / str(pid)
        try:
            name, stats = (root / "stat").read_text().split(" (", 1)[1].rsplit(") ", 1)
            fields = stats.split()
            try:
                fd_count = len(list((root / "fd").iterdir()))
            except OSError:
                fd_count = None
            samples.append({"pid": pid, "name": name, "state": fields[0], "start_ticks": int(fields[19]),
                            "cpu_ticks": int(fields[11]) + int(fields[12]), "fd": fd_count, "threads": int(fields[17]),
                            "rss_bytes": int(fields[21]) * os.sysconf("SC_PAGE_SIZE")})
            for children in (root / "task").glob("*/children"):
                pending.extend(int(child) for child in children.read_text().split())
        except (OSError, ValueError, IndexError):
            continue
    return samples


def disk_stats(device):
    for line in Path("/proc/diskstats").read_text().splitlines():
        fields = line.split()
        if fields[2] == device:
            return dict(zip(("reads", "reads_merged", "read_sectors", "read_ms", "writes", "writes_merged",
                             "write_sectors", "write_ms", "inflight", "io_ms", "weighted_ms"), map(int, fields[3:14])))
    return None


def network_stats(interface):
    for line in Path("/proc/net/dev").read_text().splitlines()[2:]:
        name, _, raw = line.partition(":")
        if name.strip() == interface:
            fields = [int(value) for value in raw.split()]
            return {"rx_bytes": fields[0], "tx_bytes": fields[8]}
    return None


def established_https(port):
    socket_count = 0
    for table in ("tcp", "tcp6"):
        try:
            lines = Path(f"/proc/net/{table}").read_text().splitlines()[1:]
        except FileNotFoundError:
            if table == "tcp6":
                continue
            raise
        for line in lines:
            fields = line.split()
            socket_count += fields[3] == "01" and int(fields[1].split(":")[-1], 16) == port
    return socket_count


def memory_stats():
    return {key[:-1]: int(value) for key, value, *_ in
            (line.split() for line in Path("/proc/meminfo").read_text().splitlines())
            if key in ("MemTotal:", "MemAvailable:")}


def media_space(media):
    space = os.statvfs(media)
    return space.f_blocks * space.f_frsize, space.f_bavail * space.f_frsize


def optional_probe(read, *args):
    try:
        return read(*args)
    except (OSError, ValueError, IndexError):
        return None


def host(media, device, interface, port):
    total, available = optional_probe(media_space, media) or (None, None)
    return {"disk": optional_probe(disk_stats, device), "network": optional_probe(network_stats, interface),
            "established_https": optional_probe(established_https, port),
            "cpu_ticks": optional_probe(lambda: list(map(int, Path("/proc/stat").read_text().splitlines()[0].split()[1:]))),
            "memory_kib": optional_probe(memory_stats),
            "io_pressure": optional_probe(lambda: Path("/proc/pressure/io").read_text().strip()),
            "media_total_bytes": total, "media_available_bytes": available}


def read_pid(source):
    if isinstance(source, str):
        with Path(source).open() as handle:
            return int(handle.readline())
    return source


def edge_limited(row):
    return "REJECTED" in (row.get("source_limit"), row.get("site_limit"))


def log_timestamp(value):
    timestamp = optional_probe(datetime.fromisoformat, value)
    return timestamp if timestamp and timestamp.tzinfo else None


class LogTail:
    def __init__(self):
        self.key = None
        self.offset = 0

    def read(self, path):
        if not path:
            return None, False
        try:
            with Path(path).open("rb") as handle:
                entry = os.fstat(handle.fileno())
                identity = (entry.st_dev, entry.st_ino)
                if self.key != identity or entry.st_size < self.offset:
                    self.offset = 0
                    self.key = identity
                skipped = entry.st_size - self.offset > 2_000_000
                handle.seek(max(self.offset, entry.st_size - 2_000_000))
                if skipped:
                    handle.readline()
                events = []
                for line in handle:
                    if not line.endswith(b"\n"):
                        break
                    self.offset = handle.tell()
                    try:
                        row = json.loads(line)
                        if isinstance(row, dict):
                            events.append(row)
                    except (ValueError, UnicodeError):
                        continue
                return events, skipped
        except OSError:
            return None, False


def metric_value(raw, name):
    if raw:
        for line in raw.splitlines():
            if line.startswith(name + " "):
                return optional_probe(lambda: float(line.split()[1]))
    return None


def backup_signals(path, now):
    unavailable = {"backup_failed": 0, "backup_catalog_failed": 0, "backup_stale": 1,
                   "restore_check_failed": 0, "restore_check_stale": 1}
    if path is None:
        return {}, None
    try:
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "rb") as stream:
            if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                return unavailable, None
            data = stream.read(4097)
        if len(data) > 4096:
            return unavailable, None
        record = json.loads(data)

        def stale(field, limit):
            timestamp = record.get(field)
            maximum = record[limit]
            if type(maximum) is not int or maximum <= 0 or timestamp is None:
                return 1
            age = (now - datetime.fromisoformat(timestamp)).total_seconds()
            return int(not 0 <= age < maximum)

        return {"backup_failed": int(record.get("backup_outcome") == "failed"),
                "backup_catalog_failed": int(record.get("catalog_outcome") == "failed"),
                "backup_stale": stale("last_success_at", "stale_after_seconds"),
                "restore_check_failed": int(record.get("restore_outcome") == "failed"),
                "restore_check_stale": stale("last_restore_verified_at", "restore_stale_after_seconds")}, record.get("last_run_id")
    except (OSError, KeyError, ValueError, TypeError):
        return unavailable, None


class Sampler:
    def __init__(self, config, *, pg_command=None, pg_env=None):
        self.config = config
        self.context = ssl.create_default_context(cafile=config.get("ca"))
        self.pg_command = pg_command or [str(Path(config["pg_bin"]) / "psql")]
        self.pg_env = pg_env
        self.tails = {name: LogTail() for name in ("api", "worker", "edge")}
        for name in ("api", "worker"):
            source = config.get("logs", {}).get(name)
            if isinstance(source, dict):
                from observe_journal import JournalTail

                self.tails[name] = JournalTail(source)
        self.enqueued = OrderedDict()
        self.started = OrderedDict()
        self.previous = None
        self.request_outcomes = {}

    def logs(self):
        result = {"cache": {}, "first_playable_ms": [], "edge_status": {},
                  "edge_rejected": None, "non_limit_429_503": {}, "truncated": [], "missing": [],
                  "source_rejected": None, "site_rejected": None, "api_outcomes": None}
        self.request_outcomes.clear()

        def remember(request_id, cause):
            if self.config.get("probe_result_file") and isinstance(request_id, str) and len(request_id) <= 36:
                if len(self.request_outcomes) >= 1024:
                    self.request_outcomes.pop(next(iter(self.request_outcomes)))
                self.request_outcomes[request_id] = cause

        counts = Counter()
        for name in ("api", "worker", "edge"):
            log_path = self.config.get("logs", {}).get(name)
            rows, skipped = self.tails[name].read(log_path)
            if rows is None:
                if log_path:
                    result["missing"].append(name)
                continue
            if skipped:
                result["truncated"].append(name)
            if name == "edge":
                result.update(edge_rejected=0, source_rejected=0, site_rejected=0)
            api_outcomes = Counter()
            for row in rows:
                if name == "edge":
                    status = row.get("status")
                    if isinstance(status, int) and 100 <= status <= 599:
                        key = str(status)
                        result["edge_status"][key] = result["edge_status"].get(key, 0) + 1
                        if edge_limited(row):
                            result["edge_rejected"] += 1
                            if row.get("site_limit") == "REJECTED":
                                result["site_rejected"] += 1
                                remember(row.get("request_id"), "shared_admission")
                            if row.get("source_limit") == "REJECTED":
                                result["source_rejected"] += 1
                                if row.get("site_limit") != "REJECTED":
                                    remember(row.get("request_id"), "source_limit")
                        elif status in (429, 503):
                            other = result["non_limit_429_503"]
                            other[key] = other.get(key, 0) + 1
                    continue
                fields = row.get("fields", {})
                if not isinstance(fields, dict):
                    continue
                event, job = fields.get("event"), fields.get("job_id")
                if name == "api" and event == "request":
                    cause = fields.get("cause")
                    category = None
                    if fields.get("error_code") == "MEDIA_GONE":
                        category = "media"
                    elif fields.get("status") == 429:
                        category = "account_limit"
                    elif isinstance(cause, str):
                        if cause in SHARED_ADMISSION:
                            category = "shared_admission"
                        elif cause == "transcode_queue":
                            category = "transcode"
                        elif cause in DATABASE_CAUSES:
                            category = "database"
                    if category:
                        api_outcomes[category] += 1
                        remember(fields.get("request_id"), category)
                timestamp = row.get("timestamp")
                if not isinstance(job, str) or not isinstance(timestamp, str) or not event:
                    continue
                if event == "derived_enqueued":
                    counts["miss"] += 1
                    self.enqueued[job] = timestamp
                elif event in ("derived_cache_hit", "derived_reused"):
                    counts["hit" if event == "derived_cache_hit" or fields.get("state") == "succeeded"
                           else "coalesced"] += 1
                elif event == "derived_ffmpeg_started":
                    self.started.setdefault(job, timestamp)
                elif event == "derived_snapshot_published" and job in self.started:
                    started = self.started.pop(job)
                    enqueued = self.enqueued.pop(job, None)
                    finished = log_timestamp(timestamp)
                    started = log_timestamp(started)
                    enqueued = log_timestamp(enqueued) if enqueued else None
                    if finished is None or started is None:
                        continue
                    result["first_playable_ms"].append({
                        "from_encoder_ms": (finished - started).total_seconds() * 1000,
                        "from_enqueue_ms": (finished - enqueued).total_seconds() * 1000 if enqueued else None})
            for values in (self.enqueued, self.started):
                while len(values) > 4096:
                    values.popitem(last=False)
            if name == "api":
                result["api_outcomes"] = dict(api_outcomes)
        result["cache"] = dict(counts)
        return result

    def sample(self):
        begin = time.monotonic()
        config = self.config
        with ThreadPoolExecutor(max_workers=7) as workers:
            probes = {f"{name}_{kind}": workers.submit(fetch, config[name] + endpoint, self.context,
                       config.get("token_file") if name == "api" and kind == "metrics" else None)
                      for name in READY_SERVICES for kind, endpoint in
                      (("ready", "/readyz"), ("health", "/healthz"), ("metrics", "/metrics"))}
            pg_result = workers.submit(pg_query, self.pg_command, self.pg_env, config.get("derived_queue", False))
            processes, missing = {}, []
            for name in PROCESS_GROUPS:
                source = config.get("pids", {}).get(name)
                pid = optional_probe(read_pid, source)
                processes[name] = process_tree(pid) if isinstance(pid, int) and pid > 0 else []
                if source is not None and not processes[name]:
                    missing.append(f"processes.{name}")
            machine = host(config["media"], config["disk"], config["interface"], config["https_port"])
            logs = self.logs()
            replies = {name: future.result() for name, future in probes.items()}
            pg = pg_result.result()
        missing.extend(f"host.{name}" for name, value in machine.items() if value is None)
        missing.extend(f"logs.{name}" for name in logs["missing"])
        elapsed = begin - self.previous if self.previous else None
        self.previous = begin
        metrics = {name: replies[f"{name}_metrics"].get("body") for name in READY_SERVICES}
        signals = {f"{name}_ready": int(replies[f"{name}_ready"]["status"] == 200) for name in READY_SERVICES}
        available, total = machine["media_available_bytes"], machine["media_total_bytes"]
        edge_rates_known = elapsed and "edge" not in logs["truncated"] and logs["edge_rejected"] is not None
        api_outcomes = logs["api_outcomes"] if elapsed and "api" not in logs["truncated"] else None
        signals.update(pg_up=int(pg is not None), scrapes_ok=int(all(metrics.values())),
                       local_telemetry_ok=int(not missing),
                       pg_lock_waiters=pg["lock_waiters"] if pg else None,
                       scan_oldest_s=pg.get("scan_oldest_s") if pg and "scan_oldest_s" in pg else
                       metric_value(metrics["worker"], "ab_scan_oldest_waiting_seconds"),
                       realtime_oldest_s=pg.get("realtime_oldest_s") if pg else None,
                       media_free_fraction=available / total if available is not None and total else None,
                       media_unavailable=api_outcomes.get("media", 0) if api_outcomes is not None else None,
                       transcode_rejections=api_outcomes.get("transcode", 0) if api_outcomes is not None else None,
                       edge_rejections_per_s=logs["edge_rejected"] / elapsed if edge_rates_known else None,
                       non_limit_429_503_per_s=sum(logs["non_limit_429_503"].values()) / elapsed if edge_rates_known else None)
        now = datetime.now(timezone.utc)
        backup, backup_run_id = backup_signals(config.get("backup_status_file"), now)
        signals.update(backup)
        return {"at_s": begin, "utc": now.isoformat(), "duration_s": time.monotonic()-begin, "backup_run_id": backup_run_id,
                "status": {name: response["status"] for name, response in replies.items()}, "metrics": metrics,
                "pg": pg, "host": machine, "processes": processes, "logs": logs, "signals": signals, "missing": missing}


class Alerts:
    def __init__(self, config):
        self.rules = config["rules"]
        self.max_gap = config["max_sample_gap_s"]
        self.last = None
        self.active = {}
        self.since = {}
        self.healthy = Counter()
        self.observed = {}
        self.recovered = {}

    def evaluate(self, sample):
        now = sample["at_s"]
        if self.last is not None and (now <= self.last or now - self.last > self.max_gap):
            self.since.clear()
            self.healthy.clear()
        self.last = now
        breaching, resolving, started = {}, set(), set()
        for rule in self.rules:
            name = rule["name"]
            if rule.get("unless_probe") and "probe" in sample:
                continue
            value = sample["signals"].get(rule["signal"])
            observed = sample.get("probe", {}).get("at_ns") if rule.get("probe_samples") else now
            if observed is None or value is None or not math.isfinite(value):
                self.since.pop(name, None)
                self.healthy.pop(name, None)
                continue
            threshold = rule["threshold"]
            breach = value < threshold if rule["operator"] == "lt" else value > threshold
            fresh = self.observed.get(name) != observed
            self.observed[name] = observed
            if breach:
                breaching[name] = value
                self.healthy.pop(name, None)
                since = self.since.setdefault(name, now)
                if fresh and name not in self.active and now - since >= rule["for_s"]:
                    key = f"{sample.get('monitor_id', 'replay')}:{name}:{since}"
                    self.active[name] = (since, hashlib.sha256(key.encode()).hexdigest(), False)
                    started.add(name)
            else:
                self.since.pop(name, None)
                if name in self.active and fresh:
                    self.healthy[name] += 1
                    if self.healthy[name] >= rule.get("healthy_samples", 1):
                        resolving.add(name)

        # Decide using the complete sample, including parents that breach before their window ends.
        current = ({name for name, (_, _, notified) in self.active.items() if notified} | breaching.keys()) - resolving
        self.recovered.update(dict.fromkeys(resolving, now + sample.get("duration_s", 0)))
        transitions = []
        for rule in self.rules:
            name = rule["name"]
            if name not in self.active:
                continue
            since, incident, notified = self.active[name]
            parents = rule.get("suppress_by", [])
            parent = next((name for name in parents if name in current), None)
            if parent is None and rule.get("probe_samples") and name in breaching:
                # The collector can see the same slow probe result on both sides of recovery.
                probe_start = sample["probe"]["at_ns"] / 1e9
                parent = next((name for name in parents if probe_start < self.recovered.get(name, 0)), None)
            if name in resolving:
                self.active.pop(name)
                self.healthy.pop(name, None)
                state, disposition = "resolved", "notify" if notified else "no_firing_sent"
            elif name in breaching and not notified and (name in started or parent is None):
                state, disposition = "firing", "suppressed" if parent else "notify"
                self.active[name] = (since, incident, parent is None)
            else:
                continue
            event = {"name": name, "state": state, "at_s": now, "utc": sample.get("utc"),
                     "duration_s": round(now - since, 6), "value": sample["signals"][rule["signal"]],
                     "threshold": rule["threshold"], "incident_id": incident, "event_id": f"{incident}:{state}",
                     "release_id": sample.get("release_id"), "action": rule["action"],
                     "impact": rule.get("impact", name), "disposition": disposition, "suppressed_by": parent,
                     "runbook": "deploy/stage8/README.md#监控与故障取证"}
            if name.startswith(("Backup", "RestoreCheck")):
                event["backup_run_id"] = sample.get("backup_run_id")
            if name in {"UserPathUnavailable", "SiteRejected", "ProbeUnavailable", "MediaUnavailable",
                        "CertificateExpiring", "PgUnavailable"} and "probe" in sample:
                event["probe"] = sample["probe"]
            transitions.append(event)
        return transitions


def release_identity():
    root = Path(__file__).resolve().parents[2]
    manifest = root / "release-manifest.json"
    if not manifest.exists():
        manifest = root.parent / manifest.name
    try:
        return json.loads(manifest.read_text())["release_id"]
    except (OSError, KeyError, ValueError):
        try:
            return (root / "REVISION").read_text().strip()
        except OSError:
            return "development"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rules", type=Path, default=Path(__file__).with_name("alerts.json"))
    actions = parser.add_subparsers(dest="action", required=True)
    sample = actions.add_parser("sample")
    sample.add_argument("config", type=Path)
    sample.add_argument("--interval", type=float, default=5)
    sample.add_argument("--count", type=int, default=0)
    probe = actions.add_parser("probe")
    probe.add_argument("config", type=Path)
    probe.add_argument("--count", type=int, default=0)
    replay = actions.add_parser("replay")
    replay.add_argument("samples", type=Path)
    args = parser.parse_args()
    if args.action == "probe":
        from observe_probe import run

        if args.count < 0:
            parser.error("count must be nonnegative")
        try:
            run(json.loads(args.config.read_text()), args.count)
        except (OSError, ValueError, TypeError, KeyError, AttributeError):
            parser.exit(2, "Reader probe configuration, lock or output file could not be used.\n")
        return
    rules = json.loads(args.rules.read_text())
    alerts = Alerts(rules)
    if args.action == "replay":
        monitor = None
        with args.samples.open() as records:
            for line in records:
                row = json.loads(line)
                if row.get("monitor_id") != monitor:
                    monitor = row.get("monitor_id")
                    alerts = Alerts(rules)
                for alert in alerts.evaluate(row):
                    print(json.dumps(alert))
        return
    if not math.isfinite(args.interval) or args.interval <= 0 or args.count < 0:
        parser.error("interval must be positive and count nonnegative")
    config = json.loads(args.config.read_text())
    sampler = Sampler(config)
    user_path = delivery = None
    if config.get("probe_result_file"):
        from observe_signals import UserPathSignals

        try:
            user_path = UserPathSignals(config)
        except (OSError, ValueError, TypeError):
            parser.exit(2, "Invalid reader probe result configuration.\n")
    if config.get("alert_receiver"):
        from observe_delivery import Delivery

        try:
            delivery = Delivery(config)
        except (OSError, ValueError, TypeError, AttributeError):
            parser.exit(2, "Invalid alert receiver configuration.\n")
    monitor_id, release_id = uuid4().hex, release_identity()
    stopping = threading.Event()
    signal.signal(signal.SIGTERM, lambda *_: stopping.set())
    try:
        count = 0
        while not stopping.is_set() and (args.count == 0 or count < args.count):
            row = sampler.sample()
            row.update(monitor_id=monitor_id, release_id=release_id)
            if user_path:
                user_path.update(row, sampler.request_outcomes)
            row["alerts"] = alerts.evaluate(row)
            if delivery:
                row["delivery"] = delivery.submit(row["alerts"])
            print(json.dumps(row), flush=True)
            count += 1
            if args.count == 0 or count < args.count:
                stopping.wait(max(0, args.interval - (time.monotonic() - row["at_s"])))
    finally:
        if delivery:
            delivery.close()


if __name__ == "__main__":
    main()
