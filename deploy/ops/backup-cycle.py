#!/usr/bin/env python3
"""Debian scheduled logical backup, encrypted retention and isolated restore checks."""
import argparse
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
import fcntl
import json
import os
from pathlib import Path
import shutil
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
from uuid import UUID, uuid4

import backup

HERE = Path(__file__).resolve().parent
RUN_ERRORS = (OSError, ValueError, KeyError, TypeError, tarfile.TarError, subprocess.SubprocessError)
COPY_FAILURES = {
    "integrity_failed_at": "integrity",
    "decryption_failed_at": "decryption",
    "restore_failed_at": "restore verification",
}


def read_private(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        metadata = os.fstat(stream.fileno())
        backup.require(stat.S_ISREG(metadata.st_mode) and metadata.st_mode & 0o077 == 0,
                       f"expected a private regular file: {path.name}")
        raw = stream.read(16385)
        backup.require(len(raw) <= 16384, f"configuration too large: {path.name}")
        return json.loads(raw)


def write_atomic(path, data, mode=0o600):
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".status-", delete=False) as stream:
        pending = Path(stream.name)
        try:
            stream.write((json.dumps(data, sort_keys=True) + "\n").encode())
            stream.flush()
            os.fchmod(stream.fileno(), mode)
            os.fsync(stream.fileno())
            os.replace(pending, path)
            backup.sync_directory(path.parent)
        finally:
            pending.unlink(missing_ok=True)


@contextmanager
def exclusive_lock(path):
    fd = os.open(path, os.O_CREAT | os.O_WRONLY | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    with os.fdopen(fd, "wb") as stream:
        backup.require(stat.S_ISREG(os.fstat(stream.fileno()).st_mode), "expected a regular backup lock")
        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def date(value):
    return datetime.fromisoformat(value)


def command(config, argv, *, env=None, capture=True):
    return subprocess.run(argv, env=env, check=True, timeout=config["step_timeout_seconds"],
                          text=True, capture_output=capture)


def check_private_key(key):
    fd = os.open(key, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    try:
        mode = os.fstat(fd).st_mode
        backup.require(stat.S_ISREG(mode) and mode & 0o077 == 0, "private key must be a restricted regular file")
    finally:
        os.close(fd)


def archive(config, source, output):
    with output.open("xb") as stream:
        class LimitedOutput:
            def write(self, data):
                backup.require(stream.tell() + len(data) <= config["max_plaintext_bytes"],
                               "backup exceeds plaintext budget")
                return stream.write(data)

        with tarfile.open(fileobj=LimitedOutput(), mode="w|", format=tarfile.PAX_FORMAT) as tar:
            tar.add(source, arcname="bundle", filter=lambda member: member.replace(
                uid=os.getuid(), gid=os.getgid(), uname="", gname="", deep=False))


def unarchive(plain, output):
    with tarfile.open(plain, "r:") as tar:
        seen = {}
        # The authenticated archive still has to obey the closed bundle format.
        for member in tar:
            path = Path(member.name)
            backup.require(path.parts[:1] == ("bundle",) and member.name == path.as_posix()
                           and ".." not in path.parts and member.name not in seen
                           and (len(path.parts) == 1 and member.isdir() or seen.get(path.parent.as_posix()) == "directory")
                           and (member.isdir() or member.isfile() or member.islnk())
                           and not member.issparse() and member.mode & ~0o777 == 0,
                           "unsupported backup archive member")
            backup.require(not member.islnk() or seen.get(member.linkname) == "file",
                           "invalid backup archive hard link")
            seen[member.name] = "file" if member.isfile() or member.islnk() else "directory"
        tar.extractall(output, filter=lambda member, _: member.replace(
            uid=os.getuid(), gid=os.getgid(), uname="", gname="", deep=False))
    plain.unlink()
    return output / "bundle"


def stored_record(store, bundle_id):
    directory = store / bundle_id
    backup.require(directory.is_dir() and not directory.is_symlink(), "encrypted backup directory missing")
    entry = directory / "record.json"
    record = read_private(entry)
    payload = directory / "backup.cms"
    size = payload.lstat()
    backup.require(record["bundle_id"] == bundle_id and stat.S_ISREG(size.st_mode)
                   and record["bytes"] == size.st_size, "incomplete encrypted backup directory")
    return record | {"allocated_bytes": (size.st_blocks + entry.stat().st_blocks + directory.stat().st_blocks) * 512}


def inventory(store):
    for directory in store.iterdir():
        try:
            if str(UUID(directory.name)) != directory.name:
                continue
        except ValueError:
            continue
        yield stored_record(store, directory.name)


def restore_receipt(store, state):
    marker = store / ".restore-verified.json"
    try:
        verified = read_private(marker)
    except FileNotFoundError:
        return None
    if verified["schema"] == state["schema"]:
        if state.get("last_verified_bundle_id") != verified["bundle_id"]:
            for field in COPY_FAILURES:
                state.pop(f"last_verified_{field}", None)
        state.update(last_verified_bundle_id=verified["bundle_id"], last_restore_verified_at=verified["verified_at"])
    return verified


def matches_receipt(record, verified):
    return record is not None and all(record[key] == verified[key] for key in ("bundle_id", "schema", "sha256", "point"))


def mark_recoverable(state, record):
    if record["schema"] == state["schema"]:
        state.update(restored_bundle_id=record["bundle_id"], recoverable_at=record["point"]["database_time"])


def latest_record(records):
    return max(records, key=lambda record: record.get("completed_at", record["created_at"]), default=None)


def archive_state(records, state):
    for field in ("latest_bundle_id", "last_success_at"):
        state.pop(field, None)
    latest = latest_record(record for record in records if record["schema"] == state["schema"])
    if latest:
        state.update(latest_bundle_id=latest["bundle_id"], last_success_at=latest.get("completed_at", latest["created_at"]))


def save_record(store, record):
    write_atomic(store / record["bundle_id"] / "record.json",
                 {key: value for key, value in record.items() if key != "allocated_bytes"})


def report_copy_failure(state, record, field):
    if state.get("last_verified_bundle_id") == record["bundle_id"]:
        state.pop("restored_bundle_id", None)
        state.pop("recoverable_at", None)
        state[f"last_verified_{field}"] = record[field]
        state["restore_outcome"] = "failed"


def remember_copy_failure(store, state, record, field):
    new = field not in record
    if new:
        record[field] = backup.stamp()
    report_copy_failure(state, record, field)
    if new:
        save_record(store, record)


def check_ciphertext(store, state, record):
    path = store / record["bundle_id"] / "backup.cms"
    if backup.digest(path) != record["sha256"]:
        remember_copy_failure(store, state, record, "integrity_failed_at")
        raise ValueError("encrypted backup digest mismatch")
    return path


def decrypt_archive(config, store, state, record, encrypted, output):
    try:
        keyring = config["keyring"][record["recipient"]]
        certificate = Path(keyring["certificate"])
        key = Path(keyring["private_key"])
        check_private_key(key)
        backup.require(backup.digest(certificate) == record["recipient"], "recipient certificate does not match backup")
        command(config, ["prlimit", f"--fsize={config['max_plaintext_bytes']}", "--", "openssl", "cms",
                         "-decrypt", "-binary", "-inform", "DER", "-in", encrypted,
                         "-recip", certificate, "-inkey", key, "-out", output])
    except RUN_ERRORS:
        remember_copy_failure(store, state, record, "decryption_failed_at")
        raise


def check_receipted_copy(config, store, state, verified):
    """Check that the restore receipt still describes a decryptable copy."""
    state.pop("restored_bundle_id", None)
    state.pop("recoverable_at", None)
    if verified is not None:
        identity = verified["bundle_id"]
        backup.require(str(UUID(identity)) == identity, "invalid restore receipt identity")
        record = stored_record(store, identity)
        backup.require(matches_receipt(record, verified), "restore receipt does not match the archive catalog")
        faults = [field for field in COPY_FAILURES if field in record]
        for field in faults:
            report_copy_failure(state, record, field)
        if faults:
            raise ValueError(f"verified backup has an unresolved {COPY_FAILURES[faults[0]]} failure")
        encrypted = check_ciphertext(store, state, record)
        # Authenticate the whole CMS payload with the configured recipient key.
        # A receipt check does not need a second plaintext copy on disk.
        decrypt_archive(config, store, state, record, encrypted, os.devnull)
        mark_recoverable(state, record)


def read_status(path):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            if stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                raw = stream.read(4097)
                if len(raw) <= 4096 and isinstance(data := json.loads(raw), dict):
                    return data
    except (OSError, ValueError):
        pass
    return {}


def retention(config, records, protect, now):
    by_age = sorted(records, key=lambda record: record["created_at"])
    expired = now - timedelta(days=config["retention_days"])
    remove = [r for r in by_age if r["bundle_id"] not in protect and date(r["created_at"]) < expired]
    kept = [r for r in by_age if r not in remove]
    usage = sum(r["allocated_bytes"] for r in kept)
    for record in kept:
        if usage <= config["max_archive_bytes"]:
            break
        if record["bundle_id"] not in protect:
            usage -= record["allocated_bytes"]
            remove.append(record)
    backup.require(usage <= config["max_archive_bytes"], "archive budget cannot retain the protected backups")
    return [record["bundle_id"] for record in remove]


def snapshot(config, state, store, work, now, records, verified):
    backup.require(shutil.disk_usage(store).free >= config["min_free_bytes"], "backup target below free-space floor")
    source = work / "bundle"
    arguments = [sys.executable, "-B", HERE / "backup.py", "backup", "--quiesced", "--output", source]
    for name in ("media", "config", "secrets", "release_manifest", "root_from", "root_on_host", "layout"):
        if name in config:
            arguments.extend(("--" + name.replace("_", "-"), config[name]))
    try:
        command(config, config["fence"])
        snapshot_result = json.loads(command(config, arguments).stdout)
    finally:
        command(config, config["resume"])
    payload_id = snapshot_result["bundle_id"]
    staging = work / "encrypted"
    staging.mkdir(mode=0o700)
    plain = work / "bundle.tar"
    archive(config, source, plain)
    target = staging / "backup.cms"
    cert = Path(config["recipient_certificate"])
    recipient = backup.digest(cert)
    command(config, ["openssl", "cms", "-encrypt", "-aes-256-gcm", "-binary", "-stream",
                     "-outform", "DER", "-in", plain, "-out", target, cert])
    record = {"bundle_id": payload_id, "created_at": now.isoformat(), "completed_at": backup.stamp(),
              "point": snapshot_result["boundary"], "schema": len(snapshot_result["ledger"]),
              "recipient": recipient, "sha256": backup.digest(target), "bytes": target.stat().st_size}
    write_atomic(staging / "record.json", record)
    record["allocated_bytes"] = sum(p.stat().st_blocks * 512 for p in (target, staging / "record.json", staging))
    # Older stores may contain a verified copy that was never marked on disk.
    # Establish a durable receipt through a real restore before pruning them.
    protected = {payload_id, verified["bundle_id"]} if verified else {payload_id, *(r["bundle_id"] for r in records)}
    remove = retention(config, records + [record], protected, now)
    backup.require(shutil.disk_usage(store).free >= config["min_free_bytes"], "backup target below free-space floor")
    backup.sync_tree(staging)
    if remove:
        try:
            check_receipted_copy(config, store, state, verified)
        except RUN_ERRORS:
            state["catalog_outcome"] = "failed"
            raise
    backup.publish_new(staging, store / payload_id)
    for old in remove:
        shutil.rmtree(store / old)
    backup.sync_directory(store)
    state.update(latest_bundle_id=payload_id, last_success_at=record["completed_at"], backup_outcome="ok")
    return {"record": record, "pruned": remove}


def backup_action_state(config, state):
    outcomes = ("backup_outcome", "restore_outcome", "catalog_outcome")
    if any(state.get(field) == "failed" for field in outcomes):
        state["state"] = "failed"
    else:
        state["state"] = "verified" if state.get("restored_bundle_id") else "unverified"
    state["checked_at"] = backup.stamp()
    write_atomic(Path(config["status_file"]), state, config.get("status_mode", 0o644))


def restore_check(config, state, store, work, bundle_id):
    backup.require(bundle_id is not None, "no archived backup for this schema")
    backup.require(str(UUID(bundle_id)) == bundle_id, "invalid stored bundle identity")
    record = stored_record(store, bundle_id)
    encrypted = check_ciphertext(store, state, record)
    plain = work / "authenticated.tar"
    decrypt_archive(config, store, state, record, encrypted, plain)
    try:
        path = unarchive(plain, work)
        manifest = backup.verify(path)
        backup.require(manifest["bundle_id"] == bundle_id and manifest["boundary"] == record["point"]
                       and len(manifest["ledger"]) == record["schema"] == config["schema"],
                       "decrypted bundle does not match its catalog entry")
        environment = os.environ | {"AB_RESTORE_BUNDLE": str(path), "AB_RESTORE_BUNDLE_ID": bundle_id}
        command(config, config["verify_restore"], env=environment)
    except RUN_ERRORS:
        remember_copy_failure(store, state, record, "restore_failed_at")
        if state.get("last_verified_bundle_id") == bundle_id:
            state["catalog_outcome"] = "failed"
        raise
    faults = record.keys() & COPY_FAILURES.keys()
    if faults:
        for field in faults:
            record.pop(field)
        save_record(store, record)
    at = backup.stamp()
    write_atomic(store / ".restore-verified.json",
                 {k: record[k] for k in ("bundle_id", "schema", "sha256", "point")} | {"verified_at": at})
    state.update(recoverable_at=record["point"]["database_time"], restored_bundle_id=bundle_id,
                 last_verified_bundle_id=bundle_id, last_restore_verified_at=at, restore_outcome="ok")
    for field in COPY_FAILURES:
        state.pop(f"last_verified_{field}", None)
    return {"bundle_id": bundle_id, "point": record["point"], "restore_checked": True}


def run_archive(config, args, state, now):
    stage = "archive_access"
    try:
        store = Path(config["archive_store"])
        mode = store.lstat().st_mode
        backup.require(stat.S_ISDIR(mode) and mode & 0o077 == 0, "archive store must be a private directory")
        stage = "archive_lock"
        with exclusive_lock(store / ".lock"):
            stage = "archive_catalog"
            indexed = False
            try:
                verified = restore_receipt(store, state)
                try:
                    records = list(inventory(store))
                    archive_state(records, state)
                    indexed = True
                finally:
                    # A different incomplete entry must not hide an intact recovery point.
                    check_receipted_copy(config, store, state, verified)
                state["catalog_outcome"] = "ok"
            except RUN_ERRORS:
                state["catalog_outcome"] = "failed"
                if args.bundle_id is None:
                    raise
            stage = "encrypt_and_retain" if args.action == "backup" else "decrypt_and_restore"
            with tempfile.TemporaryDirectory(dir=store, prefix=".work-") as work:
                if args.action == "backup":
                    return snapshot(config, state, store, Path(work), now, records, verified)
                if args.bundle_id:
                    selected = str(args.bundle_id)
                else:
                    latest = latest_record(record for record in records if record["schema"] == config["schema"]
                                           and "integrity_failed_at" not in record)
                    selected = latest["bundle_id"] if latest else None
                result = restore_check(config, state, store, Path(work), selected)
                if indexed:
                    state["catalog_outcome"] = "ok"
                return result
    except RUN_ERRORS as error:
        if stage in ("archive_access", "archive_lock", "archive_catalog"):
            state["catalog_outcome"] = "failed"
        outcome = "backup_outcome" if args.action == "backup" else "restore_outcome"
        state.update(failure_stage=stage, **{outcome: "failed"})
        raise ValueError(f"{stage}: {failure(error)}") from None


def main():
    os.umask(0o077)
    def interrupt(signum, _):
        raise InterruptedError(f"interrupted by signal {signum}")

    signal.signal(signal.SIGTERM, interrupt)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("backup", "verify"))
    parser.add_argument("config", type=Path)
    parser.add_argument("--bundle-id", type=UUID, help="verify a specific archived backup with the configured ledger")
    args = parser.parse_args()
    if args.bundle_id is not None and args.action != "verify":
        parser.error("--bundle-id is only available for verify")
    run_id = str(uuid4())
    try:
        config = read_private(args.config)
        for setting in ("max_plaintext_bytes", "max_archive_bytes", "retention_days", "min_free_bytes",
                        "stale_after_seconds", "restore_stale_after_seconds", "step_timeout_seconds"):
            backup.require(type(config[setting]) is int and config[setting] > 0, f"{setting} must be a positive integer")
        status = Path(config["status_file"])
        # Serialize status writers before accessing the archive. A competing run
        # must not replace the status of the invocation that holds this lock.
        with exclusive_lock(status.with_name(f".{status.name}.lock")):
            now = datetime.now(timezone.utc)
            state = read_status(status)
            schema = config["schema"]
            if state.get("schema") != schema:
                state = {}
            for field in ("failure_stage", "restored_bundle_id", "recoverable_at"):
                state.pop(field, None)
            state.update(schema=schema, last_run_id=run_id, last_action=args.action,
                         last_attempt_at=now.isoformat(), stale_after_seconds=config["stale_after_seconds"],
                         restore_stale_after_seconds=config["restore_stale_after_seconds"])
            try:
                result = run_archive(config, args, state, now)
            finally:
                backup_action_state(config, state)
        print(json.dumps({"action": args.action, "run_id": run_id, "state": "ok",
                          "catalog_outcome": state["catalog_outcome"]} | result))
    except (OSError, ValueError, KeyError) as error:
        print(json.dumps({"action": args.action, "run_id": run_id, "state": "failed", "error": failure(error)}))
        return 1
    return 0


def failure(error):
    # Child output can include paths, guard SQL or configuration. Journal only an exit and tool.
    if isinstance(error, subprocess.CalledProcessError):
        return f"{Path(error.cmd[0]).name} exit {error.returncode}"
    if isinstance(error, subprocess.TimeoutExpired):
        return f"{Path(error.cmd[0]).name} timed out"
    if isinstance(error, KeyError):
        return "required configuration or recovery credential missing"
    if isinstance(error, InterruptedError):
        return str(error)
    if isinstance(error, OSError):
        return f"{type(error).__name__} errno {error.errno}"
    return str(error)


if __name__ == "__main__":
    sys.exit(main())
