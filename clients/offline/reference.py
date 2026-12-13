#!/usr/bin/env python3
"""Linux protocol reference client for fixed-version offline audiobooks."""
import argparse
from dataclasses import dataclass
from datetime import datetime, timezone
import fcntl
import getpass
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import ssl
import stat
import subprocess
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlsplit
from urllib.request import HTTPSHandler, HTTPRedirectHandler, Request, build_opener
from uuid import UUID, uuid4

API = "/api/v1"
CHUNK = 64 * 1024
DISK_BYTES = 2 * 1024**3
DISK_FILES = 512
MAX_QUEUE = 3500
BATCH_BYTES = 4096
MAX_LISTEN_MS = 30_000
RATE = 48_000
FORMATS = [{"container": container, "codec": codec} for container, codec in
           (("mp3", "mp3"), ("mp4", "aac"), ("mp4", "alac"), ("flac", "flac"),
            ("ogg", "opus"), ("ogg", "vorbis"), ("wav", "pcm_s16le"),
            ("wav", "pcm_s24le"), ("wav", "pcm_s32le"), ("wav", "pcm_f32le"), ("wav", "pcm_u8"))]


class Failure(Exception):
    pass


class Network(Failure):
    pass


class Remote(Failure):
    def __init__(self, status, details):
        self.status = status
        self.code = details.get("code", "")
        self.details = details.get("details") or {}
        super().__init__(f"HTTP {status} {self.code} {details.get('message', '')}".strip())


@dataclass(frozen=True)
class Decoded:
    book_ms: int
    listened_ms: int
    error: str | None = None


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def identifier(value):
    if str(UUID(value)) != value:
        raise Failure("Identifiers must use canonical UUID notation")
    return value


def utc():
    return datetime.now(timezone.utc)


def json_bytes(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def sync_directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def position(timeline, ms):
    if not 0 <= ms <= timeline["duration_ms"]:
        raise Failure("Position is outside this media version")
    track = next((t for t in timeline["tracks"] if ms < t["offset_ms"] + t["duration_ms"]),
                 timeline["tracks"][-1])
    return {"media_version_id": timeline["media_version_id"], "track_id": track["track_id"],
            "track_ms": ms - track["offset_ms"], "book_ms": ms}


def https_origin(origin):
    url = urlsplit(origin)
    if (url.scheme != "https" or not url.hostname or url.username is not None
            or url.path or url.query or url.fragment):
        raise Failure("Use an HTTPS origin without a path")
    return url.hostname, url.port or 443


class Profile:
    def __init__(self, path, *, ca=None, max_bytes=DISK_BYTES, app_origin=None,
                 app_cert=None, app_key=None):
        self.path = Path(path)
        self.max_bytes = max_bytes
        self.app_origin = app_origin
        self.opener = None
        self.ca = ca
        self.app_cert = app_cert
        self.app_key = app_key
        if any((app_origin, app_cert, app_key)) and not all((app_origin, app_cert, app_key)):
            raise Failure("Set --app-origin, --app-cert and --app-key together")

    def __enter__(self):
        self.path.mkdir(mode=0o700, parents=True, exist_ok=True)
        if self.path.stat().st_mode & 0o077:
            raise Failure("Use a private profile directory with mode 0700")
        self.lock = (self.path / "lock").open("a")
        try:
            fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.state_file = self.path / "state.json"
            self.state = json.loads(self.state_file.read_bytes()) if self.state_file.exists() else {}
            self.files = self.path / "audio"
            self.files.mkdir(mode=0o700, exist_ok=True)
            return self
        except BaseException:
            self.lock.close()
            raise

    def __exit__(self, *_):
        self.lock.close()

    def save(self):
        temporary = self.path / "state.tmp"
        # Full disk or interrupted writes leave the previous durable record usable.
        with os.fdopen(os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "wb") as stream:
            stream.write(json_bytes(self.state))
            stream.flush()
            os.fsync(stream.fileno())
        temporary.replace(self.state_file)
        sync_directory(self.path)

    def http(self, path, method="GET", body=None, headers=None, *, auth=True):
        if not path.startswith(API + "/") or urlsplit(path).netloc:
            raise Failure("Invalid API resource path")
        headers = dict(headers or {})
        if auth:
            headers["Authorization"] = "Bearer " + self.state["auth"]["access_token"]
        if body is not None:
            headers["Content-Type"] = "application/json"
        origin = self.state["origin"]
        if self.app_origin:
            host, port = https_origin(origin)
            app_host, app_port = https_origin(self.app_origin)
            if app_host != host or app_port == port:
                raise Failure("The App ingress must use the profile hostname on a separate HTTPS port")
            origin = self.app_origin
        if self.opener is None:
            context = ssl.create_default_context(cafile=self.ca)
            if self.app_key:
                mode = Path(self.app_key).stat().st_mode
                if not stat.S_ISREG(mode) or mode & 0o077:
                    raise Failure("Use an App private key file readable only by its owner")
                context.load_cert_chain(self.app_cert, self.app_key)
            self.opener = build_opener(NoRedirect(), HTTPSHandler(context=context))
        request = Request(origin + path, data=None if body is None else json_bytes(body),
                          headers=headers, method=method)
        try:
            return self.opener.open(request, timeout=7)
        except HTTPError as error:
            with error:
                try:
                    details = json.loads(error.read(CHUNK))
                except (ValueError, http.client.HTTPException, OSError):
                    details = {}
            raise Remote(error.code, details if isinstance(details, dict) else {}) from None
        except (URLError, OSError, http.client.HTTPException) as error:
            if isinstance(getattr(error, "reason", error), ssl.SSLError):
                raise Failure("HTTPS peer verification failed") from None
            raise Network("Connection unavailable") from error

    def authorized(self, path, method="GET", body=None, headers=None):
        self.identity()
        try:
            return self.http(path, method, body, headers)
        except Remote as error:
            if error.status != 401:
                raise
        # A rotated refresh token whose response is lost requires login on
        # this same device. The profile's event queue stays intact.
        try:
            refreshed = self.payload(self.http(API + "/auth/refresh", "POST",
                                               {"refresh_token": self.state["auth"]["refresh_token"]}, auth=False))
        except Remote as error:
            if error.status in (401, 403):
                for record in self.state["downloads"].values():
                    record["denied"] = True
                self.save()
                # Credential failure applies to the whole profile, even when
                # refresh responds with 403 during a resource request.
                raise Failure(str(error)) from error
            raise
        if self.identity(refreshed) != self.identity():
            raise Failure("Refresh returned a different identity")
        self.state["auth"] = refreshed
        self.save()
        return self.http(path, method, body, headers)

    @staticmethod
    def payload(response):
        with response:
            if response.status == 204:
                return None
            try:
                raw = response.read(16 * 1024**2 + 1)
            except (OSError, http.client.HTTPException) as error:
                raise Network("Response lost before confirmation") from error
            if len(raw) > 16 * 1024**2:
                raise Failure("API response exceeds the reference client's limit")
            try:
                return json.loads(raw)
            except ValueError as error:
                raise Network("Confirmation was incomplete") from error

    def request(self, path, method="GET", body=None, key=None):
        headers = {"Idempotency-Key": key} if key else {}
        return self.payload(self.authorized(API + path, method, body, headers))

    def identity(self, auth=None):
        auth = auth if auth is not None else self.state.get("auth")
        if not auth:
            raise Failure("Log into this profile first")
        return auth["user_id"], auth["device"]["device_id"]

    def login(self, origin, username, password, name, device=None):
        https_origin(origin)
        if self.state and (origin != self.state["origin"] or username != self.state["username"]):
            raise Failure("Use a separate profile for a different account or origin")
        if self.state.get("auth"):
            current_device = self.identity()[1]
            if device and device != current_device:
                raise Failure("Use a separate profile for a different device")
            device = current_device
        self.state.setdefault("origin", origin)
        body = {"username": username, "password": password, "transport": "bearer", "device_name": name}
        if device:
            body["device_id"] = identifier(device)
        auth = self.payload(self.http(API + "/auth/login", "POST", body, auth=False))
        if self.state.get("auth") and self.identity(auth) != self.identity():
            raise Failure("Use a separate profile for this identity")
        self.state.update(auth=auth, username=username)
        for key in ("downloads", "branches", "creates", "choices"):
            self.state.setdefault(key, {})
        self.save()
        return {"user_id": self.identity()[0], "device_id": self.identity()[1]}

    def manifest(self, item, version):
        identifier(item)
        identifier(version)
        try:
            value = self.request(f"/items/{item}/media-versions/{version}/download")
        except Remote as error:
            if error.status in (401, 403, 404) and version in self.state["downloads"]:
                self.state["downloads"][version]["denied"] = True
                self.save()
            raise
        layout = value["timeline"]
        if (value["item_id"], value["media_version_id"], layout["media_version_id"]) != (item, version, version):
            raise Failure("Manifest identifies a different item or version")
        tracks = layout["tracks"]
        files = value["files"]
        if not tracks or len(files) != len(tracks) or len({f["resource_id"] for f in files}) != len(files):
            raise Failure("Manifest does not cover the complete timeline")
        offset = 0
        for ordinal, (track, entry) in enumerate(zip(tracks, files), 1):
            resource = identifier(entry["resource_id"])
            if (track["ordinal"] != ordinal or track["offset_ms"] != offset or track["duration_ms"] <= 0
                    or entry["track_ids"] != [identifier(track["track_id"])]
                    or entry["url"] != f"{API}/media/{version}/downloads/{resource}"
                    or not 1 <= entry["length_bytes"] <= 2**53 - 1
                    or not re.fullmatch(r'"[0-9a-f]{64}"', entry["etag"])
                    or not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"])):
                raise Failure("Invalid manifest entry or timeline")
            offset += track["duration_ms"]
        if offset != layout["duration_ms"]:
            raise Failure("Manifest length differs from the timeline")
        now = utc().timestamp()
        expiry = datetime.fromisoformat(value["offline_valid_until"]).timestamp()
        old = self.state["downloads"].get(version)
        if old:
            known = {entry["resource_id"]: entry for entry in old["manifest"]["files"]}
            if old["manifest"]["timeline"] != layout:
                raise Failure("Server changed the fixed timeline")
            rotated = []
            for entry in files:
                previous = known.get(entry["resource_id"])
                if previous is None or previous == entry:
                    continue
                if {**previous, "etag": entry["etag"]} != entry:
                    raise Failure("Server changed an immutable download resource")
                rotated.append(entry)
            # A verified repair can rotate the representation validator while
            # keeping the same bytes. Complete files are rechecked by digest.
            # Remove old partial files before publishing the new validator.
            for entry in rotated:
                self.resource_path(version, entry, "part").unlink(missing_ok=True)
            if rotated:
                sync_directory(self.files)
        self.state["downloads"][version] = {
            **(old or {}), "manifest": value, "until": min(expiry, now + 30 * 86400),
            "denied": False, "checked": now,
        }
        self.save()
        return value

    def resource_path(self, version, entry, suffix):
        return self.files / f"{identifier(version)}.{identifier(entry['resource_id'])}.{suffix}"

    def transfer(self, version, entry, interrupt_after=None):
        complete = self.resource_path(version, entry, "audio")
        partial = self.resource_path(version, entry, "part")
        length = entry["length_bytes"]
        if complete.exists() and complete.stat().st_size == length and digest(complete) == entry["sha256"]:
            return
        if complete.exists():
            complete.unlink()
        offset = partial.stat().st_size if partial.exists() else 0
        if offset > length:
            raise Failure("Partial file exceeds the manifest length")
        occupied = list(self.files.iterdir())
        if len(occupied) + (not partial.exists()) > DISK_FILES or (
                sum(file.stat().st_size for file in occupied) - offset + length > self.max_bytes):
            raise Failure("Download exceeds the local storage budget")
        if offset < length:
            headers = {"Range": f"bytes={offset}-", "If-Range": entry["etag"]} if offset else {}
            with self.authorized(entry["url"], headers=headers) as response:
                etag = response.headers.get_all("ETag")
                sizes = response.headers.get_all("Content-Length")
                ranges = response.headers.get_all("Content-Range")
                encoding = response.headers.get("Content-Encoding", "identity")
                if etag != [entry["etag"]] or encoding != "identity":
                    raise Failure("Download validator or encoding differs from the manifest")
                if response.status == 206 and offset:
                    if sizes != [str(length - offset)] or ranges != [f"bytes {offset}-{length - 1}/{length}"]:
                        raise Failure("206 range does not match the saved offset and length")
                    mode = "ab"
                elif response.status == 200 and sizes == [str(length)] and ranges is None:
                    # Atomically install an empty temporary file before writing a
                    # full response. Bytes from the previous representation never mix.
                    temporary = self.resource_path(version, entry, "restart")
                    temporary.touch(mode=0o600, exist_ok=True)
                    temporary.replace(partial)
                    sync_directory(self.files)
                    mode, offset = "ab", 0
                else:
                    raise Failure("Unexpected download response metadata")
                with partial.open(mode) as stream:
                    try:
                        while offset < length:
                            amount = min(CHUNK, length - offset)
                            if interrupt_after is not None:
                                amount = min(amount, interrupt_after - offset)
                                if amount <= 0:
                                    raise Network("Transfer interrupted by request")
                            chunk = response.read1(amount)
                            if not chunk:
                                raise Network("Transfer ended before the complete file arrived")
                            stream.write(chunk)
                            offset += len(chunk)
                    except (http.client.HTTPException, TimeoutError, ConnectionError) as error:
                        raise Network("Transfer interrupted") from error
                    finally:
                        stream.flush()
                        os.fsync(stream.fileno())
        if partial.stat().st_size != length or digest(partial) != entry["sha256"]:
            partial.unlink()
            sync_directory(self.files)
            raise Failure("Download SHA-256 or length did not match the manifest")
        partial.replace(complete)
        sync_directory(self.files)

    def download(self, item, version, interrupt_after=None):
        value = self.manifest(item, version)
        # One transfer at a time and the profile lock also bounds local concurrency.
        try:
            for entry in value["files"]:
                self.transfer(version, entry, interrupt_after)
            self.state["downloads"][version]["verified_manifest"] = value
            self.save()
        except Remote as error:
            if error.status in (401, 403, 404):
                self.state["downloads"][version]["denied"] = True
                self.save()
            raise
        finally:
            try:
                self.request(f"/me/downloads/{version}", method="DELETE")
            except Failure:
                pass  # The server expires leases when confirmation is unavailable.
        return value

    def permission(self, item, version, online=True):
        saved = self.state["downloads"].get(version)
        if saved is None or saved["manifest"]["item_id"] != item:
            raise Failure("Download this version before offline playback")
        if online:
            try:
                self.manifest(item, version)
            except Network:
                pass
            except Remote as error:
                if error.status not in (410, 429, 503):
                    raise
        # A valid cached copy remains useful if a remote representation is
        # retired. An expired or explicitly denied copy requires confirmation.
        saved = self.state["downloads"][version]
        now = utc().timestamp()
        if saved["denied"] or not saved["checked"] <= now < saved["until"]:
            raise Failure("Offline authorization has expired or been withdrawn. Reconnect to verify access")
        return saved.get("verified_manifest", saved["manifest"])

    def current_layout(self, item, version):
        book = self.request(f"/items/{item}")
        layout = book["timeline"]
        if layout is None or layout["media_version_id"] != version:
            raise Failure("The current media version has changed. Read the updated item or conflict")
        return layout

    def prepare(self, item, version, start=None):
        identifier(item)
        identifier(version)
        body = {"device_id": self.identity()[1], "item_id": item, "media_version_id": version,
                "capabilities": {"formats": FORMATS, "hls": False}, "preference": "auto"}
        if start is not None:
            saved = self.state["downloads"].get(version)
            layout = saved["manifest"]["timeline"] if saved else self.current_layout(item, version)
            body["start_position"] = position(layout, start)
        creates = self.state["creates"]
        if item not in creates:
            creates[item] = {"key": str(uuid4()), "body": body}
            self.save()
        command = creates[item]
        if command["body"] != body:
            raise Failure("Retry the pending session creation with its original arguments")
        try:
            reply = self.request("/playback/sessions", "POST", body, command["key"])
        except Remote as error:
            if error.status in (400, 403, 404, 409, 410, 422):
                del creates[item]
                self.save()
            raise
        session = reply["session"]
        # The reference client decodes a verified local copy. Close its online
        # playback slot while retaining the branch and its offline sync window.
        session = self.request(f"/playback/sessions/{identifier(session['session_id'])}/close", "POST")
        branch = session["branch_id"]
        self.state["branches"].setdefault(branch, {
            "session": session, "last": session["start_position"], "timeline": reply["timeline"],
            "next": 1, "base": session["initial_base_revision"], "queued": [],
        })
        del creates[item]
        self.save()
        return session

    def active(self, branch_id):
        branch = self.state["branches"][identifier(branch_id)]
        session = branch["session"]
        if session["branch_mode"] == "history_only" or branch.get("conflict"):
            raise Failure("Resolve the pending conflict or prepare a new branch for new listening")
        return branch

    @staticmethod
    def trackable(branch):
        return (branch.get("sync_error") not in ("SYNC_WINDOW_EXPIRED", "SYNC_RECEIPT_EXPIRED")
                and utc() < datetime.fromisoformat(branch["session"]["sync_deadline_at"]))

    def record_local(self, branch, action, point, listened=None):
        branch["untracked_last"] = point
        self.save()
        return {"action": action, "position": point, "listened_ms": listened,
                "durable_for_sync": False, "warning": "Sync window expired. Prepare a new branch to sync new listening"}

    def record(self, branch, action, point, listened=None):
        if sum(len(b["queued"]) for b in self.state["branches"].values()) >= MAX_QUEUE:
            raise Failure("The local sync queue is full. Reconnect and confirm events")
        session = branch["session"]
        event = {key: session[key] for key in ("session_id", "device_id", "item_id", "media_version_id")}
        event.update(event_id=str(uuid4()), sequence=branch["next"], action=action, position=point,
                     client_at=utc().isoformat().replace("+00:00", "Z"))
        if listened is not None:
            event.update(interval_start=branch["last"], listened_ms=listened)
        branch["queued"].append(event)
        branch.update(next=branch["next"] + 1, last=point)
        self.save()
        return event

    def seek(self, branch_id, ms, *, online=True):
        branch = self.active(branch_id)
        session = branch["session"]
        self.permission(session["item_id"], session["media_version_id"], online)
        target = position(branch["timeline"], ms)
        if not self.trackable(branch):
            return self.record_local(branch, "seek", target)
        return self.record(branch, "seek", target)

    def listen(self, branch_id, ms, pcm=None, *, online=True):
        if not 1 <= ms <= MAX_LISTEN_MS:
            raise Failure(f"Listen in intervals of 1–{MAX_LISTEN_MS} ms")
        branch = self.active(branch_id)
        session = branch["session"]
        version = session["media_version_id"]
        manifest = self.permission(session["item_id"], version, online)
        # Require the full ordered download and recheck all byte identities.
        entries = {entry["track_ids"][0]: entry for entry in manifest["files"]}
        paths = {track: self.resource_path(version, entry, "audio") for track, entry in entries.items()}
        for track, file in paths.items():
            entry = entries[track]
            if not file.exists() or file.stat().st_size != entry["length_bytes"] or digest(file) != entry["sha256"]:
                raise Failure("Every track must be downloaded and SHA-256 verified before playback")
        trackable = self.trackable(branch)
        start = (branch["last"] if trackable else branch.get("untracked_last", branch["last"]))["book_ms"]
        layout = manifest["timeline"]
        duration = min(ms, layout["duration_ms"] - start)
        if not duration:
            raise Failure("Seek before the end of the book to listen")
        if trackable and sum(len(b["queued"]) for b in self.state["branches"].values()) >= MAX_QUEUE:
            raise Failure("The local sync queue is full. Reconnect and confirm events")
        allowed_until = self.state["downloads"][version]["until"]
        if utc().timestamp() + duration / 1000 >= allowed_until:
            raise Failure("Offline authorization expires during this interval. Reconnect to verify access")
        if pcm:
            with (Path(pcm).open("xb") if pcm != "-" else os.fdopen(os.dup(1), "wb")) as sink:
                decoded = self.decode(layout, paths, start, duration, sink, allowed_until)
        else:
            with subprocess.Popen(["ffplay", "-loglevel", "error", "-nodisp", "-autoexit",
                                   "-f", "s16le", "-ar", str(RATE), "-ch_layout", "mono", "-i", "pipe:0"],
                                  stdin=subprocess.PIPE) as player:
                decoded = self.decode(layout, paths, start, duration, player.stdin, allowed_until)
            if player.returncode:
                raise Failure("Audio output failed")
        if not decoded.listened_ms and (decoded.error or decoded.book_ms == start):
            raise Failure(decoded.error or "No PCM decoded")
        target = position(branch["timeline"], decoded.book_ms)
        action = "listen" if decoded.listened_ms else "seek"
        save = self.record if trackable else self.record_local
        result = save(branch, action, target, decoded.listened_ms or None)
        if decoded.error:
            result = {**result, "playback_error": decoded.error}
        return result

    @staticmethod
    def decode(layout, paths, start, duration, sink, allowed_until):
        samples_per_ms = RATE // 1000
        budget = duration * samples_per_ms
        samples = 0
        started = time.monotonic()
        point = start
        error = None
        try:
            for track in layout["tracks"]:
                track_end = track["offset_ms"] + track["duration_ms"]
                if point >= track_end:
                    continue
                first = point
                wanted = min(budget - samples, (track_end - first) * samples_per_ms)
                command = ["ffmpeg", "-nostdin", "-v", "error", "-xerror",
                           "-ss", f"{(first - track['offset_ms']) / 1000:.3f}",
                           "-i", str(paths[track["track_id"]]), "-map", "0:a:0", "-t", f"{wanted / RATE:.6f}",
                           "-f", "s16le", "-ac", "1", "-ar", str(RATE), "pipe:1"]
                with subprocess.Popen(command, stdout=subprocess.PIPE) as decoder:
                    try:
                        remaining = wanted * 2
                        while remaining:
                            chunk = decoder.stdout.read(min(remaining, 1920))
                            if not chunk:
                                break
                            finish = started + (samples + len(chunk) // 2) / RATE
                            time.sleep(max(0, finish - time.monotonic()))
                            if utc().timestamp() >= allowed_until:
                                decoder.terminate()
                                return Decoded(point, samples // samples_per_ms)
                            sink.write(chunk)
                            sink.flush()
                            samples += len(chunk) // 2
                            remaining -= len(chunk)
                            point = first + (wanted - remaining // 2) // samples_per_ms
                    except BaseException:
                        decoder.terminate()
                        raise
                if decoder.returncode:
                    error = f"FFmpeg failed decoding track {track['ordinal']} (exit {decoder.returncode})"
                    break
                if remaining:
                    # A clean EOF can precede the declared track boundary.
                    # Advance the book cursor while keeping the unspent PCM budget.
                    point = track_end
                if samples == budget:
                    break
        except KeyboardInterrupt:
            pass
        return Decoded(point, samples // samples_per_ms, error)

    def conflicts(self, conflict=None):
        if conflict:
            return self.request(f"/sync/conflicts/{identifier(conflict)}")
        found = []
        path = "/sync/conflicts?state=pending"
        while path:
            page = self.request(path)
            found.extend(page["items"])
            cursor = page["next_cursor"]
            path = f"/sync/conflicts?state=pending&cursor={cursor}" if cursor else None
        return found

    def resolve(self, conflict, choice, explicit=None):
        identifier(conflict)
        if (choice == "position") != (explicit is not None):
            raise Failure("Supply --position-ms only with the position choice")
        choices = self.state["choices"]
        if conflict not in choices:
            candidate = self.conflicts(conflict)
            if candidate["resolution"]:
                return candidate["resolution"]
            body = {"expected_revision": candidate["current"]["revision"],
                    "expected_media_version_id": candidate["current_media_version_id"], "choice": choice}
            if not body["expected_media_version_id"]:
                raise Failure("There is no current media version")
            if choice == "position":
                layout = self.current_layout(candidate["item_id"], body["expected_media_version_id"])
                body["position"] = position(layout, explicit)
            choices[conflict] = {"key": str(uuid4()), "body": body, "explicit": explicit}
            self.save()
        command = choices[conflict]
        if (command["body"]["choice"], command["explicit"]) != (choice, explicit):
            raise Failure("Retry the pending choice with its original arguments")
        try:
            result = self.request(f"/sync/conflicts/{conflict}/resolve", "POST", command["body"], command["key"])
        except Remote as error:
            if error.code == "CONFLICT_RESOLVED":
                result = self.conflicts(conflict)["resolution"]
            else:
                if error.status in (400, 409, 422):
                    del choices[conflict]
                    self.save()
                raise
        del choices[conflict]
        self.save()
        return result

    def sync(self, max_events=100, max_batches=None, branch_id=None):
        if not 1 <= max_events <= 100:
            raise Failure("A batch must contain 1–100 events")
        if max_batches is not None and max_batches < 1:
            raise Failure("Choose at least one batch")
        branches = self.state["branches"]
        selected = [branches[identifier(branch_id)]] if branch_id else branches.values()
        # A reconnect confirms permissions for downloaded versions. Loss of
        # download permission alone does not remove independent sync rights.
        auth_errors = []
        for record in self.state["downloads"].copy().values():
            value = record["manifest"]
            try:
                self.manifest(value["item_id"], value["media_version_id"])
            except Remote as error:
                if error.status not in (403, 404, 409, 410):
                    raise
                auth_errors.append(str(error))
        receipts = []
        expired_branches = []
        blocked_branches = []
        archived_branches = []
        result = {"receipts": receipts, "authorization": auth_errors, "archived_branches": archived_branches,
                  "expired_branches": expired_branches, "blocked_branches": blocked_branches}
        for branch in selected:
            session = branch["session"]
            if branch.get("sync_error") == "SYNC_RECEIPT_EXPIRED":
                archived_branches.append(session["branch_id"])
                continue
            try:
                if conflict := branch.get("conflict"):
                    candidate = self.conflicts(conflict)
                    if not candidate["resolution"]:
                        continue
                    resolution = candidate["resolution"]
                    branch["session"]["branch_mode"] = resolution["branch_mode"]
                    branch["base"] = resolution["next_base_revision"]
                    branch.pop("conflict")
                    self.save()
                while branch["queued"]:
                    if max_batches is not None and len(receipts) >= max_batches:
                        return result
                    expired = branch.get("sync_error") == "SYNC_WINDOW_EXPIRED"
                    if batch := branch.get("batch"):
                        try:
                            receipt = self.request(f"/sync/batches/{batch['batch_id']}")
                        except Remote as error:
                            if error.status != 404:
                                raise
                            # A missing receipt may be hidden by revoked read
                            # access. Confirm the session before retrying the batch.
                            if not expired:
                                self.request(f"/playback/sessions/{session['session_id']}")
                            receipt = None
                    else:
                        if expired:
                            break
                        batch = {"batch_id": str(uuid4()), "branch_id": branch["session"]["branch_id"],
                                 "base_revision": branch["base"], "events": []}
                        for event in branch["queued"][:max_events]:
                            batch["events"].append(event)
                            if len(batch["events"]) > 1 and len(json_bytes(batch)) > BATCH_BYTES:
                                batch["events"].pop()
                                break
                        branch["batch"] = batch
                        self.save()
                        receipt = None
                    if receipt is None:
                        if expired:
                            break
                        try:
                            receipt = self.request("/sync/batches", "POST", batch)
                        except Remote as error:
                            if error.status == 410 and error.code == "SYNC_WINDOW_EXPIRED":
                                branch["sync_error"] = error.code
                                self.save()
                                break
                            limit = error.details.get("limit")
                            if (error.status == 429 and error.details.get("reason") == "sync_batch"
                                    and type(limit) is int and 1 <= limit < len(batch["events"])):
                                max_events = min(max_events, limit)
                                branch.pop("batch")
                                self.save()
                                continue
                            if error.status == 413 and len(batch["events"]) > 1:
                                # A definitive edge rejection allows a new batch
                                # identity for a smaller prefix of the same queue.
                                max_events = min(max_events, len(batch["events"]) // 2)
                                branch.pop("batch")
                                self.save()
                                continue
                            raise
                    events = batch["events"]
                    last = events[-1]["sequence"]
                    # This schema uses ASCII keys and only strings and integers as
                    # scalars, so sorted compact JSON is the canonical wire digest.
                    canonical = json.dumps(batch, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
                    if (receipt["durable"] is not True or receipt["batch_id"] != batch["batch_id"]
                            or receipt["request_sha256"] != hashlib.sha256(canonical).hexdigest()
                            or receipt["branch_id"] != batch["branch_id"] or receipt["base_revision"] != batch["base_revision"]
                            or receipt["accepted_through_sequence"] != last
                            or receipt["event_ids"] != [event["event_id"] for event in events]):
                        raise Failure("Durable receipt does not match the local batch")
                    branch.pop("batch")
                    branch["queued"] = [event for event in branch["queued"] if event["sequence"] > last]
                    if receipt["next_base_revision"] is not None:
                        branch["base"] = receipt["next_base_revision"]
                    if receipt["outcome"] == "history_only":
                        branch["session"]["branch_mode"] = "history_only"
                    if receipt["outcome"] == "conflict_pending":
                        branch["conflict"] = receipt["conflict_id"]
                    self.save()
                    receipts.append(receipt)
                    if branch.get("conflict"):
                        break
            except Remote as error:
                if error.status == 410 and error.code == "SYNC_RECEIPT_EXPIRED":
                    branch["sync_error"] = error.code
                    self.save()
                    archived_branches.append(session["branch_id"])
                elif error.status in (403, 404):
                    blocked_branches.append({"branch_id": session["branch_id"], "item_id": session["item_id"],
                                             "status": error.status, "code": error.code})
                else:
                    raise
            if branch.get("sync_error") == "SYNC_WINDOW_EXPIRED" and branch["queued"]:
                expired_branches.append(branch["session"]["branch_id"])
        return result

    def status(self):
        downloads = []
        for version, record in self.state["downloads"].items():
            files = []
            for entry in record["manifest"]["files"]:
                for kind in ("audio", "part"):
                    path = self.resource_path(version, entry, kind)
                    if path.exists():
                        files.append({"resource_id": entry["resource_id"], "status": kind,
                                      "bytes": path.stat().st_size, "etag": entry["etag"], "sha256": digest(path)})
            downloads.append({"version": version, "denied": record["denied"], "until": record["until"], "files": files})
        return {"identity": self.identity(), "downloads": downloads, "branches": self.state["branches"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", required=True, type=Path)
    parser.add_argument("--ca", help="Additional trusted HTTPS CA in PEM format")
    parser.add_argument("--app-origin", help="Enrolled App HTTPS listener on the profile hostname")
    parser.add_argument("--app-cert", help="Enrolled App device certificate in PEM format")
    parser.add_argument("--app-key", help="Private PEM key for the device certificate")
    parser.add_argument("--disk-bytes", type=int, default=DISK_BYTES)
    commands = parser.add_subparsers(dest="command", required=True)
    login = commands.add_parser("login")
    login.add_argument("origin")
    login.add_argument("username")
    login.add_argument("--device-name", default="Linux offline reference")
    login.add_argument("--device-id")
    for name in ("download", "prepare"):
        command = commands.add_parser(name)
        command.add_argument("item")
        command.add_argument("version")
        if name == "prepare":
            command.add_argument("--start-ms", type=int)
    for name in ("seek", "listen"):
        command = commands.add_parser(name)
        command.add_argument("branch")
        command.add_argument("milliseconds", type=int)
        command.add_argument("--offline", action="store_true", help="Use the already verified offline permission")
        if name == "listen":
            command.add_argument("--pcm", help="Write raw 48 kHz mono s16le to a new file, or - for stdout")
    sync = commands.add_parser("sync")
    sync.add_argument("--events-per-batch", type=int, default=100)
    sync.add_argument("--max-batches", type=int)
    sync.add_argument("--branch", help="Synchronize only this branch")
    conflicts = commands.add_parser("conflicts")
    conflicts.add_argument("id", nargs="?")
    resolve = commands.add_parser("resolve")
    resolve.add_argument("id")
    resolve.add_argument("choice", choices=("branch", "current", "position"))
    resolve.add_argument("--position-ms", type=int)
    commands.add_parser("status")
    args = parser.parse_args()
    try:
        with Profile(args.profile, ca=args.ca, max_bytes=args.disk_bytes, app_origin=args.app_origin,
                     app_cert=args.app_cert, app_key=args.app_key) as client:
            match args.command:
                case "login":
                    result = client.login(args.origin, args.username, getpass.getpass(), args.device_name, args.device_id)
                case "download":
                    result = client.download(args.item, args.version)
                case "prepare":
                    result = client.prepare(args.item, args.version, args.start_ms)
                case "seek":
                    result = client.seek(args.branch, args.milliseconds, online=not args.offline)
                case "listen":
                    result = client.listen(args.branch, args.milliseconds, args.pcm, online=not args.offline)
                case "sync":
                    result = client.sync(args.events_per_batch, args.max_batches, args.branch)
                case "conflicts":
                    result = client.conflicts(args.id)
                case "resolve":
                    result = client.resolve(args.id, args.choice, args.position_ms)
                case "status":
                    result = client.status()
            print(json.dumps(result, indent=2, ensure_ascii=False),
                  file=sys.stderr if args.command == "listen" and args.pcm == "-" else sys.stdout)
    except (Failure, OSError, ValueError, KeyError) as error:
        print(str(error), file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
