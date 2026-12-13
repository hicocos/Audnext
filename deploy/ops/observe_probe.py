"""Bounded reader-path observations through the configured HTTPS edge."""
from contextlib import contextmanager
from datetime import datetime, timezone
import fcntl
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import signal
import ssl
import stat
import tempfile
import time
from urllib.parse import urlencode, urlsplit
from uuid import UUID

API = "/api/v1"
REQUEST_ID = re.compile(r"[a-fA-F0-9]{32}|[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}")
SAFE_CODE = re.compile(r"[A-Z_]{1,48}")
BOOT_ID = Path("/proc/sys/kernel/random/boot_id")
MAX_REPORT = 8192
LOCAL_FAILURES = {"credentials_file", "ca_configuration", "authorization", "sample_configuration",
                  "account_limit", "rate_limit", "protocol"}
FAILURES = LOCAL_FAILURES | {"tls", "certificate", "network", "timeout", "upstream", "media", "transcode",
                            "login_backoff"}


def utc():
    return datetime.now(timezone.utc).isoformat()


def bounded_int(value, low, high):
    if type(value) is not int or not low <= value <= high:
        raise ValueError("integer outside configured bounds")
    return value


def read_regular(path, limit, *, secret=False):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "rb") as handle:
        mode = os.fstat(handle.fileno()).st_mode
        if not stat.S_ISREG(mode) or secret and mode & 0o077:
            raise ValueError("expected a regular file with the required permissions")
        data = handle.read(limit + 1)
    if len(data) > limit:
        raise ValueError("file exceeds size budget")
    return data


class Deadline(TimeoutError):
    pass


@contextmanager
def deadline(seconds):
    def expired(*_):
        raise Deadline()

    previous = signal.signal(signal.SIGALRM, expired)
    signal.setitimer(signal.ITIMER_REAL, seconds)
    try:
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous)


class ProbeFailure(Exception):
    pass


class Probe:
    def __init__(self, config):
        self.origin = urlsplit(config["origin"])
        if (self.origin.scheme != "https" or not self.origin.hostname or self.origin.username is not None
                or self.origin.path not in ("", "/") or self.origin.query or self.origin.fragment):
            raise ValueError("expected an HTTPS origin")
        self.port = self.origin.port or 443
        self.ca = config.get("ca")
        self.app_cert = config.get("app_cert")
        self.app_key = config.get("app_key")
        if bool(self.app_cert) != bool(self.app_key):
            raise ValueError("configure both the App probe certificate and key")
        if self.app_key and not all(Path(path).is_absolute() for path in (self.app_cert, self.app_key)):
            raise ValueError("expected absolute App credential paths")
        self.credentials = config["credentials_file"]
        self.output = Path(config["result_file"])
        if not self.output.is_absolute() or not Path(self.credentials).is_absolute():
            raise ValueError("expected absolute file paths")
        self.device = str(UUID(config["device_id"]))
        self.library = str(UUID(config["library_id"]))
        self.item = str(UUID(config["item_id"]))
        self.version = str(UUID(config["version_id"]))
        self.track = str(UUID(config["track_id"]))
        query = config.get("catalog_query", "")
        if not isinstance(query, str) or len(query) > 160:
            raise ValueError("invalid catalog query")
        filters = {"library_id": self.library, "limit": 10}
        if query:
            filters["q"] = query
        self.catalog = "/items?" + urlencode(filters)
        self.media = f"/media/{self.version}/tracks/{self.track}"
        self.size = bounded_int(config["range_bytes"], 1, 8192)
        self.total = bounded_int(config["track_bytes"], self.size, 2**53 - 1)
        self.digest = config["range_sha256"]
        if not re.fullmatch(r"[0-9a-f]{64}", self.digest):
            raise ValueError("expected a lowercase SHA-256")
        self.interval = bounded_int(config.get("interval_s", 15), 5, 300)
        self.timeout = bounded_int(config.get("timeout_s", 5), 1, 10)
        self.login_interval = bounded_int(config.get("login_interval_s", 3600), 300, 86400)
        self.boot = BOOT_ID.read_text().strip()
        self.access = self.refresh = None
        self.expires = self.login_after = self.retry_after = 0

    def request(self, row, conn, stage, path, *, payload=None, expected=200):
        step = row["steps"][stage] = {"sent_ns": time.monotonic_ns()}
        headers = {"Accept-Encoding": "identity"}
        if payload is None:
            headers["Authorization"] = f"Bearer {self.access}"
        else:
            headers["Content-Type"] = "application/json"
        if stage == "media":
            headers["Range"] = f"bytes=0-{self.size - 1}"
        try:
            conn.request("GET" if payload is None else "POST", API + path,
                         body=None if payload is None else json.dumps(payload), headers=headers)
            with conn.getresponse() as reply:
                request_id = reply.getheader("X-Request-ID", "")
                code = reply.getheader("X-Error-Code", "")
                step.update(status=reply.status, request_id=request_id if REQUEST_ID.fullmatch(request_id) else None,
                            code=code if SAFE_CODE.fullmatch(code) else None)
                if reply.status != expected:
                    if reply.status == 401:
                        self.access = self.refresh = None
                    if reply.status == 429:
                        raise ProbeFailure("rate_limit" if code == "RATE_LIMITED" else "account_limit")
                    if reply.status in (401, 403, 404) or stage in ("login", "refresh") and reply.status == 409:
                        raise ProbeFailure("authorization")
                    if stage == "media" and reply.status in (200, 410, 416):
                        raise ProbeFailure("media")
                    if reply.status >= 500:
                        # Only known reason codes leave the probe. Arbitrary response bodies never do.
                        if reply.status == 503 and reply.length is not None and 0 < reply.length <= 2048:
                            try:
                                reason = json.loads(reply.read(2048)).get("details", {}).get("reason")
                            except (ValueError, AttributeError):
                                reason = None
                            if reason == "transcode_queue":
                                raise ProbeFailure("transcode")
                        raise ProbeFailure("upstream")
                    raise ProbeFailure("protocol")
                if not step["request_id"]:
                    raise ProbeFailure("protocol")
                if stage == "media":
                    step["content_range_ok"] = reply.getheader("Content-Range") == (
                        f"bytes 0-{self.size - 1}/{self.total}")
                    if (not step["content_range_ok"] or reply.length != self.size
                            or reply.getheader("Content-Encoding", "identity").lower() != "identity"
                            or self.app_cert and reply.getheader("Cache-Control") != "private, no-store"):
                        raise ProbeFailure("media")
                    data = reply.read(self.size + 1)
                    step.update(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
                    if len(data) != self.size or step["sha256"] != self.digest:
                        raise ProbeFailure("media")
                    return None
                data = reply.read(262_145)
                if len(data) > 262_144:
                    raise ProbeFailure("protocol")
                return json.loads(data)
        finally:
            step["done_ns"] = time.monotonic_ns()

    def authenticate(self, row, conn):
        now = time.monotonic()
        if self.access and now < min(self.expires, self.login_after):
            return
        if self.refresh and now < self.login_after:
            stage = "refresh"
            payload = {"refresh_token": self.refresh}
        else:
            if now < self.retry_after:
                row["backoff_cause"] = self.login_failure
                raise ProbeFailure("login_backoff")
            stage = "login"
            try:
                auth = json.loads(read_regular(self.credentials, 4096, secret=True))
                user, password = auth["username"], auth["password"]
                if not isinstance(user, str) or not isinstance(password, str) or not user or not password:
                    raise ValueError("invalid credential fields")
            except (OSError, ValueError, TypeError, KeyError) as error:
                if isinstance(error, Deadline):
                    raise
                raise ProbeFailure("credentials_file") from None
            payload = {"username": user, "password": password, "transport": "bearer",
                       "device_id": self.device, "device_name": "Audiobook synthetic reader"}
            self.retry_after = now + 30
            self.login_failure = "upstream"
        try:
            reply = self.request(row, conn, stage, f"/auth/{stage}", payload=payload)
        except ProbeFailure as failure:
            if stage == "login":
                self.login_failure = failure.args[0]
            elif failure.args[0] != "upstream":
                self.refresh = None
            raise
        if reply["device"]["device_id"] != self.device or reply["transport"] != "bearer":
            raise ProbeFailure("authorization")
        expiry = datetime.fromisoformat(reply["access_expires_at"]).timestamp() - time.time()
        self.access, self.refresh = reply["access_token"], reply["refresh_token"]
        self.expires = now + max(0, expiry - min(10, expiry / 4))
        if stage == "login":
            self.login_after = now + self.login_interval

    def sample(self):
        row = {"boot_id": self.boot, "at_ns": time.monotonic_ns(), "utc": utc(), "steps": {}}
        conn = None
        try:
            with deadline(self.timeout):
                try:
                    context = ssl.create_default_context(cafile=self.ca)
                    if self.app_key:
                        mode = Path(self.app_key).stat().st_mode
                        if not stat.S_ISREG(mode) or mode & 0o077:
                            raise ValueError("expected a private App key file")
                        context.load_cert_chain(self.app_cert, self.app_key)
                except (OSError, ValueError) as error:
                    if isinstance(error, Deadline):
                        raise
                    raise ProbeFailure("ca_configuration") from None
                conn = http.client.HTTPSConnection(self.origin.hostname, self.port, timeout=self.timeout,
                                                    context=context)
                tls = row["steps"]["tls"] = {"sent_ns": time.monotonic_ns()}
                try:
                    conn.connect()
                    peer = conn.sock.getpeercert()
                    row["certificate_seconds"] = round(ssl.cert_time_to_seconds(peer["notAfter"]) - time.time())
                finally:
                    tls["done_ns"] = time.monotonic_ns()
                self.authenticate(row, conn)
                library = self.request(row, conn, "authorization", f"/libraries/{self.library}")
                if library["library_id"] != self.library:
                    raise ProbeFailure("authorization")
                catalog = self.request(row, conn, "catalog", self.catalog)
                if not any(item["item_id"] == self.item for item in catalog["items"]):
                    raise ProbeFailure("sample_configuration")
                item = self.request(row, conn, "detail", f"/items/{self.item}")
                if (item["item_id"] != self.item or item["library_id"] != self.library
                        or item["permissions"]["play"] is not True):
                    raise ProbeFailure("authorization")
                timeline = item.get("timeline") or {}
                if (item["media_version_id"] != self.version or timeline.get("media_version_id") != self.version
                        or not any(track["track_id"] == self.track for track in timeline.get("tracks") or [])):
                    raise ProbeFailure("sample_configuration")
                self.request(row, conn, "media", self.media, expected=206)
                row["outcome"] = "ok"
        except ProbeFailure as error:
            row.update(outcome="failed", failure=error.args[0])
        except ssl.SSLCertVerificationError:
            row.update(outcome="failed", failure="certificate")
        except TimeoutError:
            row.update(outcome="failed", failure="timeout")
        except ssl.SSLError:
            row.update(outcome="failed", failure="tls")
        except (OSError, http.client.HTTPException):
            row.update(outcome="failed", failure="network")
        except (KeyError, ValueError, TypeError, AttributeError, RecursionError):
            row.update(outcome="failed", failure="protocol")
        finally:
            if conn is not None:
                conn.close()
            row["done_ns"] = time.monotonic_ns()
        return row


def publish(path, row):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, prefix=".probe-", delete=False) as handle:
        temp = Path(handle.name)
        try:
            os.fchmod(handle.fileno(), 0o640)
            json.dump(row, handle, separators=(",", ":"))
            handle.close()
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)


def run(config, count):
    probe = Probe(config)
    # The directory is provisioned for one probe writer. Keep the lock across atomic replacements.
    lock_path = probe.output.with_name(probe.output.name + ".lock")
    with os.fdopen(os.open(lock_path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600), "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        index = 0
        while count == 0 or index < count:
            row = probe.sample()
            publish(probe.output, row)
            print(json.dumps(row, separators=(",", ":")), flush=True)
            index += 1
            if count == 0 or index < count:
                time.sleep(max(0, probe.interval - (time.monotonic_ns() - row["at_ns"]) / 1e9))
