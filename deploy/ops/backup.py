#!/usr/bin/env python3
"""Quiesced logical backup and fresh-database import for PostgreSQL 17."""
import argparse
import base64
from contextlib import contextmanager
import ctypes
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
from uuid import UUID, uuid4

DEFAULT_SQL_LIMIT = 8 * 1024**3
SQL_CHUNK = 128 * 1024
MIGRATIONS = Path(__file__).resolve().parents[2] / "migrations"
LEDGER = """SELECT coalesce(json_agg(json_build_array(version,encode(checksum,'hex'))
                         ORDER BY version), '[]') FROM public._sqlx_migrations"""

ROOTS = """SELECT coalesce(json_agg(r ORDER BY root_id), '[]') FROM
 (SELECT root_id,absolute_path,marker,device,inode FROM library_roots) r;"""
ACTIVE_ROOTS = """SELECT coalesce(json_agg(r ORDER BY root_id), '[]') FROM
 (SELECT root_id,absolute_path,marker,device,inode,marker_root FROM library_roots WHERE detached_at IS NULL) r;"""
REFERENCES = """SELECT coalesce(json_agg(r ORDER BY path), '[]') FROM (
 SELECT DISTINCT 'tracks/'||encode(sha256,'hex')||'-'||size_bytes path,
        encode(sha256,'hex') sha256,size_bytes FROM media_tracks
 UNION ALL
 SELECT DISTINCT 'covers/'||encode(sha256,'hex')||'.'||extension,
        encode(sha256,'hex'),size_bytes FROM media_covers
 UNION ALL
 SELECT 'derived/objects/'||f.file_id,encode(f.sha256,'hex'),f.size_bytes
 FROM derived_files f JOIN derived_outputs o USING(job_id)
 WHERE o.retired_at IS NULL AND f.superseded_at IS NULL
 ) r;"""
# This check complements the operator's process and filesystem write fence.
WRITERS = """SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
 AND pid<>pg_backend_pid() AND coalesce(backend_type,'client backend')='client backend'"""
ACTIVE_JOBS = (
    (13, "scan_jobs", "running','cancel_requested"),
    (18, "notification_deliveries", "sending"),
)
# Cluster roles and database grants are established before import.
EMPTY = """SET LOCAL search_path TO pg_catalog;
DO $$ BEGIN
 IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname NOT IN
             ('pg_catalog','pg_toast','information_schema','public')
             AND nspname !~ '^pg_(toast_)?temp_[0-9]+$')
    OR EXISTS (SELECT 1 FROM pg_depend
               WHERE refclassid='pg_namespace'::regclass AND refobjid='public'::regnamespace)
    OR EXISTS (SELECT 1 FROM pg_class WHERE relnamespace='public'::regnamespace
               OR (oid>=16384 AND relnamespace='pg_catalog'::regnamespace))
    OR EXISTS (SELECT 1 FROM pg_proc WHERE oid>=16384 AND pronamespace='pg_catalog'::regnamespace)
    OR EXISTS (SELECT 1 FROM pg_type WHERE oid>=16384 AND typnamespace='pg_catalog'::regnamespace)
    OR EXISTS (SELECT 1 FROM pg_extension WHERE extname<>'plpgsql')
    OR EXISTS (SELECT 1 FROM pg_largeobject_metadata)
    OR EXISTS (SELECT 1 FROM pg_publication)
    OR EXISTS (SELECT 1 FROM pg_subscription WHERE subdbid=(SELECT oid FROM pg_database WHERE datname=current_database()))
    OR EXISTS (SELECT 1 FROM pg_event_trigger)
    OR EXISTS (SELECT 1 FROM pg_foreign_data_wrapper)
    OR EXISTS (SELECT 1 FROM pg_language WHERE lanname NOT IN ('internal','c','sql','plpgsql'))
    OR EXISTS (SELECT 1 FROM pg_am WHERE oid>=16384)
    OR EXISTS (SELECT 1 FROM pg_cast WHERE oid>=16384)
    OR EXISTS (SELECT 1 FROM pg_transform)
    OR EXISTS (SELECT 1 FROM pg_default_acl)
 THEN RAISE EXCEPTION 'destination database must be empty of user objects';
 END IF;
END $$;"""


def require(condition, message):
    if not condition:
        raise ValueError(message)


def pg_command(tool, *args):
    return [Path(os.environ.get("AB_PG_BIN", "/usr/lib/postgresql/17/bin")) / tool, *args]


def run(tool, *args, **kwargs):
    return subprocess.run(pg_command(tool, *args), check=True, **kwargs)


def sql(statement):
    return run("psql", "-XAtq", "-v", "ON_ERROR_STOP=1", "-c", statement,
               text=True, stdout=subprocess.PIPE).stdout.strip()


def stamp():
    return datetime.now(timezone.utc).isoformat()


def publish_new(source, destination):
    """Atomically publish a directory or file while preserving an existing destination."""
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renameat2(-100, os.fsencode(source), -100, os.fsencode(destination), 1):
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error), destination)
    sync_directory(destination.parent)


def sync_directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def digest(file):
    with file.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def migration_sections(migrations):
    files = sorted(migrations.glob("*.sql"))
    require(files, "missing migration SQL")
    if files == [migrations / "schema.sql"]:
        prefix, *sections = files[0].read_bytes().split(b"-- migration: ")
        require(not prefix and sections, "missing first migration header")
        for section in sections:
            name, _, sql = section.partition(b"\n")
            yield name, sql
    else:
        # v0.1.0 and older releases store one file per SQLx version.
        for path in files:
            yield path.stem.encode(), path.read_bytes()


def expected_ledger(version=None, migrations=MIGRATIONS):
    ledger = []
    for n, (name, sql) in enumerate(migration_sections(migrations), 1):
        require(re.fullmatch(rb"%04d_[a-z0-9_]+" % n, name)
                and sql.strip() and sql.endswith(b"\n") and b"\r" not in sql,
                f"invalid migration at version {n}")
        ledger.append([n, hashlib.sha384(sql).hexdigest()])
    return ledger[:version]


# Release verification and restore must agree on every supported migration boundary.
CURRENT_SCHEMA = len(expected_ledger())
MANIFEST_SCHEMAS = (27, 28, 29, 30, 31, 34, *range(36, CURRENT_SCHEMA + 1))
SUPPORTED_SCHEMAS = (13, 14, 26, *MANIFEST_SCHEMAS)


def check_ledger(ledger):
    require(len(ledger) in SUPPORTED_SCHEMAS and ledger == expected_ledger(len(ledger)),
            "unsupported schema ledger (version or checksum)")


def release_identity(path, ledger):
    require(path.is_file() and not path.is_symlink(), "missing regular release manifest")
    release = json.loads(path.read_text())
    require(release["config_schema"] == 1 and release["postgres_major"] == 17,
            "incompatible release configuration")
    require(release["migration_ledger"] == ledger, "release manifest ledger mismatch")
    return {"id": release["release_id"], "sha256": digest(path), "config_schema": release["config_schema"]}


GRANTS_PATH = "release/deploy/grants.sql"
TLS_LAYOUTS = {"native": ("nginx-cert.pem", "nginx-key.pem"),
               "compose": ("tls-cert.pem", "tls-key.pem")}


def pin_recovery_material(source_manifest, config, release):
    embedded = config / "release-manifest.json"
    if embedded.exists() or embedded.is_symlink():
        require(embedded.is_file() and not embedded.is_symlink() and digest(embedded) == release["sha256"],
                "configured release manifest differs from the selected release")
    else:
        with embedded.open("xb") as stream:
            stream.write(source_manifest.read_bytes())

    checksum = json.loads(embedded.read_text())["files"][GRANTS_PATH]
    grants = config / "grants.sql"
    parent = source_manifest.parent
    sources = (parent / GRANTS_PATH, parent / "deploy/grants.sql", parent / grants.name)
    if grants.exists() or grants.is_symlink():
        require(grants.is_file() and not grants.is_symlink() and digest(grants) == checksum,
                "configured grants differ from the selected release")
    else:
        pinned = next((path for path in sources if path.is_file() and not path.is_symlink()), None)
        require(pinned is not None, "release grants are missing from the bundle or installation")
        require(digest(pinned) == checksum, "release grants do not match the selected manifest")
        shutil.copyfile(pinned, grants)


def validate_recovery_material(source, data):
    if "release" not in data:
        require(len(data["ledger"]) in (13, 14), "current backup requires a release manifest")
        return
    require(release_identity(source / "config/release-manifest.json", data["ledger"]) == data["release"],
            "backup release identity mismatch")
    release = json.loads((source / "config/release-manifest.json").read_text())
    require(data["entries"].get("config/grants.sql", {}).get("sha256") ==
            release["files"][GRANTS_PATH], "backup grants do not match the release")
    layout = data.get("tls_layout", "auto")
    require(layout in ("auto", *TLS_LAYOUTS), "unsupported backup TLS layout")
    for kind, (cert_name, key_name) in TLS_LAYOUTS.items():
        certificate = source / "config" / cert_name
        tls_key = source / "secrets" / key_name
        if kind != layout and not (certificate.exists() or tls_key.exists()):
            continue
        require(certificate.is_file() and not certificate.is_symlink()
                and tls_key.is_file() and not tls_key.is_symlink() and tls_key.stat().st_mode & 0o077 == 0,
                f"incomplete {kind} TLS certificate or restricted key")
        # Public halves can be compared without exposing key material in diagnostics.
        cert_public = subprocess.check_output(
            ["openssl", "x509", "-in", certificate, "-noout", "-pubkey"], stderr=subprocess.DEVNULL, timeout=5)
        key_public = subprocess.check_output(
            ["openssl", "pkey", "-in", tls_key, "-passin", "pass:", "-pubout"], stderr=subprocess.DEVNULL, timeout=5)
        require(cert_public == key_public, f"{kind} TLS certificate and key do not match")
    for purpose, label in (("smtp", "SMTP"), ("invite", "invite")):
        if not data.get(f"requires_{purpose}_key"):
            continue
        key = source / "secrets" / f"{purpose}-key"
        require(key.is_file() and not key.is_symlink() and key.stat().st_mode & 0o037 == 0,
                f"missing restricted {label} key")
        value = key.read_bytes().strip()
        require(len(value) == 43 and len(base64.b64decode(value + b"=", altchars=b"-_", validate=True)) == 32,
                f"invalid {label} key")
    if data["requires_mfa_key"]:
        key = source / "secrets/administrator-mfa-key"
        require(key.is_file() and not key.is_symlink() and key.stat().st_mode & 0o077 == 0,
                "missing restricted administrator MFA key")
        value = key.read_bytes().strip()
        require(len(value) == 43 and len(base64.b64decode(value + b"=", altchars=b"-_", validate=True)) == 32,
                "invalid administrator MFA key")


@contextmanager
def writer_fence():
    require(sql(WRITERS) == "0", "stop all application and other database clients before taking a backup")
    # Keep SHARE locks on the source tables while pg_dump and filesystem copy run.
    # Terminating this connection releases its transaction and all the locks.
    with subprocess.Popen(pg_command("psql", "-XAtq", "-v", "ON_ERROR_STOP=1"),
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as keeper:
        def fence(command):
            keeper.stdin.write(command + "\n")
            keeper.stdin.flush()
            return keeper.stdout.readline().strip()

        try:
            pid = fence("""BEGIN; SET LOCAL lock_timeout='2s';
DO $$ DECLARE t record; BEGIN
 IF NOT pg_try_advisory_xact_lock(290861884) THEN RAISE EXCEPTION 'backup or restore is already active'; END IF;
 FOR t IN SELECT tablename FROM pg_tables WHERE schemaname='public' ORDER BY tablename LOOP
   EXECUTE format('LOCK TABLE public.%I IN SHARE MODE NOWAIT',t.tablename);
 END LOOP;
END $$; SELECT pg_backend_pid();""")
            require(pid.isdecimal(), "database writer fence could not lock the source tables")
            require(sql(WRITERS + f" AND pid<>{pid}") == "0", "database writer fence was breached")
            yield lambda: (
                require(fence("SELECT pg_backend_pid();") == pid, "database writer fence was lost"),
                require(sql(WRITERS + f" AND pid<>{pid}") == "0", "database writer fence was breached"))
        finally:
            try:
                keeper.stdin.close()
            finally:
                keeper.wait()


def media_references(version):
    query = REFERENCES
    if version >= 25:
        query = query.replace("FROM media_tracks\n", """FROM media_tracks
 JOIN media_contents USING(sha256,size_bytes)
 WHERE snapshot_installed IS DISTINCT FROM false
   AND NOT snapshot_recheck_required
   AND NOT EXISTS (SELECT FROM version_snapshot_faults f
                   WHERE f.sha256=media_tracks.sha256 AND f.size_bytes=media_tracks.size_bytes)
""")
    return json.loads(sql(query))


def hardlink_groups(groups):
    return sorted(sorted(names) for names in groups if len(names) > 1)


def inventory(folder, *, exclude_manifest=False, closed_links=False):
    """Inventory every directory and regular file, without resolving symlinks."""
    found, links, counts = {}, {}, {}
    for path in sorted(folder.rglob("*")):
        name = path.relative_to(folder).as_posix()
        metadata = path.lstat()
        mode = metadata.st_mode
        if stat.S_ISDIR(mode):
            found[name] = {"mode": stat.S_IMODE(mode), "type": "directory"}
        else:
            require(stat.S_ISREG(mode), f"unsupported filesystem entry: {name}")
            if not (exclude_manifest and name == "manifest.json"):
                identity = metadata.st_dev, metadata.st_ino
                prior = links.get(identity)
                checksum = found[prior[0]]["sha256"] if prior else digest(path)
                found[name] = {"mode": stat.S_IMODE(mode), "size_bytes": metadata.st_size,
                               "sha256": checksum, "type": "file"}
                if metadata.st_nlink > 1:
                    links.setdefault(identity, []).append(name)
                    counts[identity] = metadata.st_nlink
    if closed_links:
        require(all(len(names) == counts[key] for key, names in links.items()),
                "hard link leaves the bundle payload")
    return found, hardlink_groups(links.values())


def check_references(references, entries):
    for ref in references:
        file = entries.get(f"media/{ref['path']}", {})
        require(file.get("sha256") == ref["sha256"] and file.get("size_bytes") == ref["size_bytes"],
                f"required versioned object is unavailable or corrupt: {ref['path']}")


def copy_tree(source, destination, links=None, *, ignore=None):
    require(source.is_dir() and not source.is_symlink(), f"expected a directory: {source}")

    def copy_file(src, dst):
        metadata = os.lstat(src)
        if links is None or metadata.st_nlink == 1 or not stat.S_ISREG(metadata.st_mode):
            return shutil.copy2(src, dst)
        identity = metadata.st_dev, metadata.st_ino
        paths = links.setdefault(identity, [])
        if paths:
            os.link(paths[0], dst)
        else:
            shutil.copy2(src, dst)
        paths.append(Path(dst))
        return dst

    shutil.copytree(source, destination, symlinks=True, ignore=ignore, copy_function=copy_file)


def media_ignore(media):
    def ignore(directory, names):
        if Path(directory) in (media / "tracks", media / "covers"):
            return set(names) & {".probe-slots", ".quota.json", ".quota.lock", ".quota.tmp"}
        return ()
    return ignore


def sync_tree(root):
    for path in sorted(root.rglob("*"), key=lambda path: -len(path.parts)) + [root]:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def root_path(folder, root):
    base = folder / "roots"
    if root.get("marker_root"):
        # Keep inherited markers outside the bound folders. A single parent
        # can authenticate several roots without copying unrelated siblings.
        base /= str(UUID(root["marker"]))
    return base / str(UUID(root["root_id"]))


def root_identity(path, root, parent=None):
    require(path.is_dir() and path.resolve(strict=True) == path, "invalid scan root")
    base = path
    if root.get("marker_root"):
        base = parent if parent is not None else path.parent
        require(base in path.parents, "scan root is outside its marker directory")
    marker = base / ".audiobook-root"
    require(marker.is_file() and not marker.is_symlink(), "invalid scan root marker")
    require(str(UUID(marker.read_text().strip())) == root["marker"], "scan root marker mismatch")
    metadata = path.stat()
    return str(metadata.st_dev), str(metadata.st_ino)


def source_root(args, entry):
    runtime = Path(entry["absolute_path"])
    if args.root_from:
        require(runtime.is_relative_to(args.root_from), "registered root is outside the configured mount mapping")
        return args.root_on_host / runtime.relative_to(args.root_from)
    return runtime


def copy_scan_root(args, stage, root, copied_links):
    path = source_root(args, root)
    parent = source_root(args, {"absolute_path": root["marker_root"]}) if root.get("marker_root") else None
    require(root_identity(path, root, parent) == (root["device"], root["inode"]),
            "source scan root identity mismatch")
    target = root_path(stage, root)
    if parent:
        target.parent.mkdir(parents=True, exist_ok=True)
        marker = target.parent / ".audiobook-root"
        if not marker.exists():
            shutil.copy2(parent / ".audiobook-root", marker)
    copy_tree(path, target, copied_links)
    root_identity(target, root)


def export(args):
    with writer_fence() as recheck:
        return export_fenced(args, recheck)


def export_fenced(args, recheck):
    started = stamp()
    ledger = json.loads(sql(LEDGER))
    check_ledger(ledger)
    require(sql("SELECT count(*) FROM _sqlx_migrations WHERE NOT success") == "0", "unsuccessful schema ledger")
    version = len(ledger)
    release = release_identity(args.release_manifest, ledger) if args.release_manifest else None
    require(version <= 14 or release is not None, "current backup requires --release-manifest")
    require(args.layout == "auto" or release is not None, "explicit deployment layout requires --release-manifest")
    for since, table, states in ACTIVE_JOBS:
        if version >= since:
            require(sql(f"SELECT count(*) FROM {table} WHERE state IN ('{states}')") == "0",
                    f"drain or recover all running jobs before taking a backup: {table}")
    requires_smtp_key = version >= 34 and sql(
        "SELECT EXISTS(SELECT FROM smtp_settings WHERE password_ciphertext IS NOT NULL)") == "t"
    requires_mfa_key = (version >= 15
                        and "release/deploy/stage8/compose.accounts.yaml"
                        in json.loads(args.release_manifest.read_text())["files"]
                        and sql("SELECT EXISTS(SELECT FROM users WHERE totp_key IS NOT NULL)") == "t")
    boundary = json.loads(sql("""SELECT json_build_object('database_time',clock_timestamp(),'wal_lsn',
                              pg_current_wal_insert_lsn(),'version',current_setting('server_version'));"""))
    require(boundary["version"].startswith("17."), "PostgreSQL 17 required")
    slots = args.media / "tracks/.probe-slots"
    storage_id = sql("SELECT storage_id FROM scan_limits")
    if slots.exists():
        require(not slots.is_symlink() and all(path.is_file() and not path.is_symlink() and path.read_bytes() == b"0"
                                               for path in slots.iterdir() if path.name.isdecimal()),
                "media process slots must be clean before backup")
    if storage_id:
        require((slots / "id").is_file() and not (slots / "id").is_symlink() and
                (slots / "id").read_text().strip() == storage_id, "media storage binding does not match the database")
    roots = json.loads(sql(ACTIVE_ROOTS if version >= 37 else ROOTS))
    references = media_references(version)
    inputs = [args.media, args.config, args.secrets, *(source_root(args, root) for root in roots)]
    require(all(args.output != source and not args.output.is_relative_to(source) for source in inputs),
            "backup destination overlaps an input directory")
    with tempfile.TemporaryDirectory(dir=args.output.parent, prefix=".ab-backup-") as temp:
        stage = Path(temp) / "payload"
        stage.mkdir(mode=0o700)
        run("pg_dump", "--format=custom", "--file", stage / "database.dump")
        (stage / "database.dump").chmod(0o600)
        copied_links = {}
        if version >= 37:
            # The restored container of remapped roots is a new, distinct
            # mount. Give the directory picker a verified marker there too.
            base = stage / "roots"
            base.mkdir(mode=0o700)
            marker = base / ".audiobook-root"
            marker.write_text(str(uuid4()) + "\n")
            marker.chmod(0o444)
        for root in roots:
            copy_scan_root(args, stage, root, copied_links)
        copy_tree(args.media, stage / "media", copied_links, ignore=media_ignore(args.media))
        copy_tree(args.config, stage / "config", copied_links)
        copy_tree(args.secrets, stage / "secrets", copied_links)
        (stage / "secrets").chmod(0o700)
        if release:
            pin_recovery_material(args.release_manifest, stage / "config", release)
        entries, hardlinks = inventory(stage, closed_links=True)
        expected = hardlink_groups([path.relative_to(stage).as_posix() for path in paths]
                                   for paths in copied_links.values())
        require(hardlinks == expected, "backup copy changed hard links")
        check_references(references, entries)
        metadata = {"format": 2, "bundle_id": str(uuid4()), "ledger": ledger, "boundary": boundary,
                    "started": started, "manifest_at": stamp(), "roots": roots,
                    "references": references, "entries": entries, "hardlinks": hardlinks}
        if release:
            metadata.update(release=release, requires_mfa_key=requires_mfa_key, requires_smtp_key=requires_smtp_key,
                            requires_invite_key=version >= 38 and (args.secrets / "invite-key").exists(),
                            tls_layout=args.layout)
        validate_recovery_material(stage, metadata)
        (stage / "manifest.json").write_text(json.dumps(metadata, ensure_ascii=False, indent=2) + "\n")
        sync_tree(stage)
        recheck()
        publish_new(stage, args.output)
    return metadata


def verify(source):
    require(source.is_dir() and not source.is_symlink(), "expected a private backup directory")
    require(source.stat().st_mode & 0o077 == 0, "backup directory must be private (mode 0700)")
    manifest = source / "manifest.json"
    require(manifest.is_file() and not manifest.is_symlink(), "missing regular manifest")
    data = json.loads(manifest.read_text())
    require(data["format"] in (1, 2), "unsupported backup format")
    entries, hardlinks = inventory(source, exclude_manifest=True, closed_links=data["format"] == 2)
    require(entries == data["entries"], "backup manifest mismatch")
    require(entries.get("database.dump", {}).get("type") == "file", "missing database dump")
    if data["format"] == 2:
        require(hardlinks == data["hardlinks"], "backup hard link manifest mismatch")
    check_ledger(data["ledger"])
    require(data["boundary"]["version"].startswith("17."), "incompatible backup PostgreSQL version")
    check_references(data["references"], data["entries"])
    validate_recovery_material(source, data)
    return data


def literal(value):
    return "'" + str(value).replace("'", "''") + "'"


def expand_sql(dump, destination, limit, prefix, suffix):
    def append(chunk):
        require(destination.tell() + len(chunk) <= limit,
                f"materialized restore SQL exceeds the {limit}-byte budget")
        destination.write(chunk)

    append(prefix)
    command = pg_command("pg_restore", "--exit-on-error", "--no-owner", "--no-privileges", "--file=-", dump)
    with subprocess.Popen(command, stdout=subprocess.PIPE) as process:
        try:
            while chunk := process.stdout.read(SQL_CHUNK):
                append(chunk)
            code = process.wait()
        except BaseException:
            if process.poll() is None:
                process.kill()
            raise
        if code:
            raise subprocess.CalledProcessError(code, command)
    append(suffix)
    return destination.tell()


def copy_restore_payload(source, output, data):
    copied_links = {} if data["format"] == 2 else None
    expected = {name: entry for name, entry in data["entries"].items() if name != "database.dump"}
    linked_paths = {name for group in data.get("hardlinks", []) for name in group[1:]}
    payload_bytes = sum(entry["size_bytes"] for name, entry in expected.items()
                        if entry["type"] == "file" and name not in linked_paths)
    require(payload_bytes <= shutil.disk_usage(output).free, "restore payload exceeds available filesystem space")
    for name in ("media", "roots", "config", "secrets"):
        if (source / name).exists():
            copy_tree(source / name, output / name, copied_links)
    entries, hardlinks = inventory(output, closed_links=True)
    require(entries == expected and hardlinks == data.get("hardlinks", []), "restore copy differs from backup")
    sync_tree(output)


def restore(args):
    started = stamp()
    data = verify(args.source)
    if "release" in data:
        require(args.release_manifest is not None, "current restore requires --release-manifest")
        require(release_identity(args.release_manifest, data["ledger"]) == data["release"],
                "restore release does not match the backup; restore with its release first")
    require(not args.output.is_relative_to(args.source), "restore directory overlaps the backup")
    require(sql("SHOW server_version_num").startswith("17"), "PostgreSQL 17 required")
    require(sql(WRITERS) == "0", "destination PostgreSQL must have no other clients")
    sql(EMPTY)
    args.output.mkdir(mode=0o700)
    writing = False
    try:
        copy_restore_payload(args.source, args.output, data)
        media_verified = {"utc": stamp(), "monotonic_ns": time.monotonic_ns()}
        updates = ["SET standard_conforming_strings=on; SET search_path TO public,pg_catalog;"]
        expected = literal(json.dumps(data["ledger"], separators=(",", ":")))
        updates.append(f"""DO $$ BEGIN
 IF ({LEDGER})::jsonb IS DISTINCT FROM {expected}::jsonb
    OR EXISTS (SELECT FROM public._sqlx_migrations WHERE NOT success)
 THEN RAISE EXCEPTION 'imported schema ledger differs from backup'; END IF;
END $$;""")
        # --no-privileges discards the source ACLs, including explicit PUBLIC
        # revocations. PostgreSQL otherwise creates routines with PUBLIC EXECUTE.
        # Protect definer routines and the invoker functions whose migrations
        # revoke PUBLIC before commit. Older schemas lack some signatures.
        # deploy/grants.sql reinstalls the named service privileges.
        updates.append("""DO $$ DECLARE routine regprocedure; BEGIN
 FOR routine IN SELECT oid::regprocedure FROM pg_proc
     WHERE pronamespace='public'::regnamespace
       AND (prosecdef OR oid IN (
           to_regprocedure('public.erase_reader_account(uuid)'),
           to_regprocedure('public.account_limits(uuid)'),
           to_regprocedure('public.telegram_binding_required(uuid)'),
           to_regprocedure('public.clear_removed_site_message()'),
           to_regprocedure('public.deliver_site_messages_on_signup()')
       )) LOOP
   EXECUTE format('REVOKE EXECUTE ON ROUTINE %s FROM PUBLIC',routine);
 END LOOP;
END $$;""")
        for entry in data["roots"]:
            target = root_path(args.output, entry)
            device, inode = root_identity(target, entry)
            destination = args.runtime_root / target.relative_to(args.output / "roots") if args.runtime_root else target
            parent = f"marker_root={literal(destination.parent)}," if entry.get("marker_root") else ""
            updates.append(f"""UPDATE library_roots SET absolute_path={literal(destination)},{parent}
             device={literal(device)}, inode={literal(inode)}, generation=generation+1,
             trust_local_moves=false WHERE root_id={literal(entry['root_id'])} AND marker={literal(entry['marker'])};""")
        updates.append("UPDATE scan_limits SET storage_id=NULL;")
        prefix = ("SET TRANSACTION ISOLATION LEVEL READ COMMITTED;\n"
                  f"SELECT pg_catalog.pg_advisory_xact_lock(290861884);\n{EMPTY}\n").encode()
        suffix = ("\n" + "\n".join(updates) + "\n").encode()
        # Stage the SQL under the destination's space boundary, before any
        # changes can be sent to PostgreSQL.
        with tempfile.TemporaryFile(dir=args.output) as import_sql:
            sql_bytes = expand_sql(args.source / "database.dump", import_sql,
                                   args.max_sql_bytes, prefix, suffix)
            import_sql.seek(0)
            writing = True
            run("psql", "-Xq", "--single-transaction", "-v", "ON_ERROR_STOP=1", "-f", "-",
                stdin=import_sql, stdout=subprocess.DEVNULL)
    except BaseException as error:
        # Exit 3 with ON_ERROR_STOP means the transaction rolled back. Keep the
        # copied bytes if a lost connection may have hidden a commit.
        if not writing or isinstance(error, subprocess.CalledProcessError) and error.returncode == 3:
            shutil.rmtree(args.output)
        raise
    return {"bundle_id": data["bundle_id"], "boundary": data["boundary"], "started": started,
            "committed": stamp(), "roots": len(data["roots"]), "references": len(data["references"]),
            "payload_verified": media_verified,
            "materialized_sql_bytes": sql_bytes, "max_sql_bytes": args.max_sql_bytes}


def positive_bytes(value):
    result = int(value)
    if result <= 0:
        raise argparse.ArgumentTypeError("must be a positive byte count")
    return result


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    backup = commands.add_parser("backup")
    backup.add_argument("--quiesced", required=True, action="store_true", help="confirm all source writes are fenced")
    for name in ("media", "config", "secrets", "output"):
        backup.add_argument("--" + name, required=True, type=absolute)
    backup.add_argument("--root-from", type=absolute)
    backup.add_argument("--root-on-host", type=absolute)
    backup.add_argument("--release-manifest", type=absolute)
    backup.add_argument("--layout", choices=("auto", *TLS_LAYOUTS), default="auto",
                        help="require the selected deployment's TLS files, or check any recognized pair")
    check = commands.add_parser("verify")
    check.add_argument("source", type=absolute)
    load = commands.add_parser("restore")
    load.add_argument("source", type=absolute)
    load.add_argument("output", type=absolute)
    load.add_argument("--runtime-root", type=absolute)
    load.add_argument("--release-manifest", type=absolute)
    load.add_argument("--max-sql-bytes", type=positive_bytes, default=DEFAULT_SQL_LIMIT,
                      help="limit temporary expanded SQL bytes on the destination filesystem")
    args = parser.parse_args()
    try:
        if args.action == "restore":
            report = restore(args)
        else:
            if args.action == "backup":
                require(bool(args.root_from) == bool(args.root_on_host), "provide both mount mapping arguments")
                data = export(args)
            else:
                data = verify(args.source)
            report = {key: data[key] for key in ("bundle_id", "boundary", "started", "manifest_at", "ledger")}
            report.update(files=len(data["entries"]), references=len(data["references"]),
                          format=data["format"], hardlink_groups=len(data.get("hardlinks", [])))
        print(json.dumps(report, indent=2))
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")


def absolute(path):
    return Path(os.path.abspath(path))


if __name__ == "__main__":
    main()
