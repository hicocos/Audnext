#!/usr/bin/env python3
"""Build and consume the deployment manifest for a fixed Debian release."""
import argparse
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile

# The executable can be run from the writable release tree it is about to verify.
sys.dont_write_bytecode = True

from backup import CURRENT_SCHEMA, MANIFEST_SCHEMAS, digest, expected_ledger, publish_new, require, sync_directory

NAME = re.compile(r"[a-z0-9][a-z0-9._-]{0,100}")
REVISION = re.compile(r"[0-9a-f]{40}")
REQUIRED = ("database", "core", "auth", "playback", "offline", "jobs", "restore", "release",
            "capacity")
SHELL_ENTRY = re.compile(r'^// Web assets: (/assets/[a-f0-9]{32}/)shell\.json$', re.MULTILINE)
LEGACY_SHELL_ENTRY = re.compile(r'from "(/assets/[a-f0-9]{32}/)sw\.js"')


def write(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n")


def json_file(path):
    return json.loads(path.read_text())


def file_map(root):
    entries = {}
    for path in sorted(root.rglob("*")):
        name = path.relative_to(root).as_posix()
        if name == "release-manifest.json":
            continue
        metadata = path.lstat()
        if stat.S_ISLNK(metadata.st_mode):
            require(path.resolve(strict=True).is_relative_to(root), f"link leaves release: {name}")
            entries[name] = "link:" + os.readlink(path)
        elif stat.S_ISREG(metadata.st_mode):
            entries[name] = digest(path)
        else:
            require(stat.S_ISDIR(metadata.st_mode), f"unsupported release entry: {name}")
    return entries


def output(*args):
    return subprocess.check_output(args, text=True, timeout=30).strip()


def image_identity(reference):
    data = json.loads(output("docker", "image", "inspect", reference))[0]
    require((data["Os"], data["Architecture"]) == ("linux", "amd64"), "unsupported image platform")
    return data["Id"]


def media_binding(prefix, package, script):
    env = {k: v for k, v in os.environ.items() if k not in ("LD_PRELOAD", "LD_LIBRARY_PATH")}
    env.update(AB_FFMPEG=str(prefix / "bin/ffmpeg"), AB_FFPROBE=str(prefix / "bin/ffprobe"),
               AB_TRANSCODE_TOOLCHAIN_REVISION=package)
    rows = subprocess.check_output(["sh", script], env=env, text=True, timeout=30).splitlines()
    require(len(rows) == 9, "incomplete media loader binding")
    binding = []
    for line in rows[1:]:
        kind, tool, configured, resolved, checksum = line.split("\t")
        name = Path(configured).name if kind == "tool" else configured
        binding.append([kind, tool, name, str(Path(resolved).relative_to(prefix)), checksum])
    return binding


def primary_shell(web, *, allow_legacy=True):
    worker = (web / "sw.js").read_text()
    entry = SHELL_ENTRY.search(worker)
    legacy = LEGACY_SHELL_ENTRY.search(worker)
    if allow_legacy:
        entry = entry or legacy
    else:
        require(legacy is None, "release Web root imports a legacy playback worker")
    require(entry is not None, "missing versioned Web entry point")
    asset = web / entry[1].strip("/")
    return asset, json_file(asset / "shell.json")


def keep_primary_web(previous_root, web):
    source, shell = primary_shell(previous_root / "release/web")
    target = web / "assets" / source.name
    # Keep the original URLs for old open pages. The root retirement script
    # must be the only worker distributed by the new release.
    retained = {name: checksum for name, checksum in file_map(source).items()
                if Path(name).name != "sw.js"}
    if target.exists():
        require(retained == file_map(target), "versioned Web assets conflict")
    else:
        shutil.copytree(source, target, ignore=shutil.ignore_patterns("sw.js"))
    return target.name, sum(Path(name).name != "sw.js" for name in shell)


def release_ledger(release, schema):
    migrations = release / "migrations"
    ledger = expected_ledger(schema, migrations)
    latest = max((int(path.name.split("_", 1)[0]) for path in migrations.glob("[0-9]*.sql")), default=0)
    require(len(ledger) == latest == schema and ledger == expected_ledger(schema), "release ledger mismatch")
    return ledger


def operations_path(files):
    # A previous release stays at its original paths, including on rollback.
    paths = [path for path in ("deploy/ops", "deploy/stage8") if f"release/{path}/backup.py" in files]
    require(len(paths) == 1, "missing or ambiguous release tools")
    return paths[0]


def release_web_shell(web, files, schema):
    if schema >= 30:
        require("release/web/app/index.html" in files, "incomplete release: web/app/index.html")
        require(not any(name.startswith("release/web/assets/") and Path(name).name == "sw.js" for name in files),
                "release Web assets include a versioned worker")
    return primary_shell(web, allow_legacy=schema < 30)


def retain_previous_web(root, previous_root, expected_id):
    previous = verify(previous_root)
    require(previous["release_id"] == expected_id and previous["offline_data_schema"] == 1,
            "previous Web release differs from the declared compatible predecessor")
    require(set(previous["images"]) == {"app", "postgres"},
            "release predecessor must include its qualified Compose image pair")
    asset, count = keep_primary_web(previous_root, root / "release/web")
    write(root / "previous-web.json", {"release_id": expected_id, "asset": asset, "files_in_shell": count,
                                      "manifest_sha256": digest(previous_root / "release-manifest.json"),
                                      "window": "immediate-predecessor"})


def create(root, release_id, previous, image_refs, input_provenance=None):
    release = root / "release"
    revision = (release / "REVISION").read_text().strip()
    require(NAME.fullmatch(release_id) and REVISION.fullmatch(revision), "invalid release identity")
    files = file_map(root)
    ledger = release_ledger(release, CURRENT_SCHEMA)
    _, web = release_web_shell(release / "web", files, CURRENT_SCHEMA)
    package = files["media/audiobook-ffmpeg.deb"]
    binding = media_binding(root / "media/opt/audiobook-ffmpeg", package,
                            release / operations_path(files) / "media-binding.sh")
    images = {}
    for name, reference, archive in image_refs:
        require(name in ("app", "postgres") and archive in files, "incomplete image archive")
        images[name] = {"reference": reference, "id": image_identity(reference), "archive": archive,
                        "archive_sha256": files[archive]}
    require(set(images) in (set(), {"app", "postgres"}), "supply both OCI images")
    manifest = {"manifest_schema": 1, "config_schema": 1, "release_id": release_id,
            "source_commit": revision, "previous_release": previous,
            "platform": "linux/amd64", "postgres_major": 17, "migration_ledger": ledger,
            "images": images, "files": files, "web_shell": web,
            "offline_data_schema": 1, "compatible_rollback": "exact-ledger",
            "required_reports": list(REQUIRED), "input_provenance": input_provenance or {},
            "native_dependencies": platform_dependencies(),
            "media_package_sha256": package, "media_binding": binding}
    if (root / "previous-web.json").is_file():
        manifest["previous_web"] = json_file(root / "previous-web.json")
    return manifest


def platform_dependencies():
    pg = Path(os.environ.get("AB_PG_BIN", "/usr/lib/postgresql/17/bin"))
    paths = [Path("/usr/sbin/nginx")] + [pg / tool for tool in ("postgres", "pg_dump", "pg_restore", "psql")]
    return {path.name: {"sha256": digest(path), "version": output(path, "--version")
                        if path.name != "nginx" else subprocess.run([path, "-v"], check=True, text=True,
                                                                      capture_output=True).stderr.strip()}
            for path in paths}


def verify(root):
    path = root / "release-manifest.json"
    manifest = json_file(path)
    require(manifest["manifest_schema"] == manifest["config_schema"] == 1
            and manifest["platform"] == "linux/amd64" and manifest["postgres_major"] == 17
            and NAME.fullmatch(manifest["release_id"]) and REVISION.fullmatch(manifest["source_commit"]),
            "invalid release manifest identity")
    files = file_map(root)
    expected = manifest["files"]
    require(expected == files, "release payload differs: " +
            ", ".join(sorted(name for name in expected.keys() | files.keys()
                             if expected.get(name) != files.get(name))[:12]))
    release = root / "release"
    require(manifest["source_commit"] == (release / "REVISION").read_text().strip(), "release revision mismatch")
    ledger = manifest["migration_ledger"]
    schema = len(ledger)
    require(schema in MANIFEST_SCHEMAS and ledger == release_ledger(release, schema),
            "release ledger mismatch")
    ops = operations_path(expected)
    required_files = ("bin/audiobook-api", "bin/audiobook-worker", "web/index.html", "web/sw.js",
                      "deploy/grants.sql", f"{ops}/backup.py")
    if schema >= 28:
        required_files += (f"{ops}/abs-export.py",)
    for filename in required_files:
        require("release/" + filename in expected, f"incomplete release: {filename}")
    primary, shell = release_web_shell(release / "web", files, schema)
    require(shell == manifest["web_shell"], "primary Web shell differs from the manifest")
    assets = {primary.name}
    retained = manifest.get("previous_web")
    if retained:
        require(retained == json_file(root / "previous-web.json")
                and retained["release_id"] == manifest["previous_release"]
                and retained["window"] == "immediate-predecessor"
                and re.fullmatch(r"[a-f0-9]{32}", retained["asset"])
                and re.fullmatch(r"[a-f0-9]{64}", retained["manifest_sha256"]),
                "previous Web asset record differs from the manifest")
        assets.add(retained["asset"])
        require(f"release/web/assets/{retained['asset']}/shell.json" in expected,
                "missing previous Web shell")
    require({path.name for path in (release / "web/assets").iterdir()
             if re.fullmatch(r"[a-f0-9]{32}", path.name)} == assets,
            "Web payload has an undeclared asset version")
    require(set(manifest["images"]) in (set(), {"app", "postgres"}), "incomplete image pair")
    for image in manifest["images"].values():
        require(re.fullmatch(r"sha256:[0-9a-f]{64}", image["id"])
                and files[image["archive"]] == image["archive_sha256"], "image identity mismatch")
    return manifest


def compatible_successor(root, manifest, successor):
    later = verify(successor)
    retained = later.get("previous_web", {})
    require(later["previous_release"] == manifest["release_id"]
            and retained.get("manifest_sha256") == digest(root / "release-manifest.json")
            and later["offline_data_schema"] == manifest["offline_data_schema"]
            and later["migration_ledger"] == manifest["migration_ledger"],
            "rollback requires the successor bound to this predecessor with a compatible ledger and Web schema")
    return later


def native(root, manifest, directory, rollback_from=None):
    require(platform.machine() == "x86_64" and manifest["native_dependencies"] == platform_dependencies(),
            "native dependencies differ from the qualified Debian binaries")
    with tempfile.TemporaryDirectory(prefix=".install-", dir=directory.parent) as temp:
        staging = Path(temp) / "installation"
        shutil.copytree(root / "release", staging)
        shutil.copytree(root / "media/opt/audiobook-ffmpeg", staging / "media-tools", symlinks=True)
        binding = media_binding(staging / "media-tools", manifest["media_package_sha256"],
                                staging / operations_path(manifest["files"]) / "media-binding.sh")
        require(binding == manifest["media_binding"], "installed media loader binding differs")
        shutil.copy2(root / "release-manifest.json", staging)
        for name, checksum in manifest["files"].items():
            if name.startswith("release/"):
                require(digest(staging / name.removeprefix("release/")) == checksum, "installation payload differs")
        if rollback_from:
            compatible_successor(root, manifest, rollback_from)
            added, _ = keep_primary_web(rollback_from, staging / "web")
        else:
            added = None
        sync_install(staging)
        publish_new(staging, directory)
    return added


def sync_install(directory):
    for path in sorted(directory.rglob("*"), key=lambda entry: -len(entry.parts)):
        if not path.is_symlink():
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
            try:
                os.fsync(fd)
            finally:
                os.close(fd)
    sync_directory(directory)


def check_compose_budgets(command, env):
    rendered = subprocess.check_output(command + ["config", "--format", "json"], env=env)
    services = json.loads(rendered)["services"]
    for service in ("db", "api", "worker", "edge"):
        for field in ("cpus", "mem_limit"):
            raw = services[service].get(field)
            try:
                limit = float(raw)
            except (TypeError, ValueError, OverflowError):
                limit = 0
            # Linux CFS uses a 1 ms minimum quota in the default 100 ms period.
            # Docker rejects memory limits below 6 MiB.
            minimum = 0.01 if field == "cpus" else 6 * 1024**2
            require(math.isfinite(limit) and limit >= minimum,
                    f"{service}.{field} must be at least {minimum} {'CPU' if field == 'cpus' else 'bytes'}")


def compose_rollback(root, manifest, successor, command, env):
    later = compatible_successor(root, manifest, successor)
    pg_id = manifest["images"]["postgres"]["id"]
    require(set(later["images"]) == {"app", "postgres"} and later["images"]["postgres"]["id"] == pg_id,
            "Compose rollback requires the same PostgreSQL image")
    asset, _ = primary_shell(successor / "release/web")
    app_ids = {manifest["images"]["app"]["id"], later["images"]["app"]["id"]}
    database = subprocess.check_output(command + ["ps", "-q", "db"], env=env, text=True, timeout=30).split()
    apps = subprocess.check_output(command + ["ps", "-aq", "api", "worker", "edge"],
                                   env=env, text=True, timeout=30).split()
    require(len(database) == 1 and output("docker", "inspect", "--format", "{{.Image}}", database[0]) == pg_id
            and len(apps) == 3 and all(output("docker", "inspect", "--format", "{{.Image}}", app) in app_ids for app in apps),
            "Compose project must contain the selected app pair and running PostgreSQL image")
    override = {"services": {"edge": {"volumes": [
        {"type": "bind", "source": str(asset), "target": f"/opt/audiobook/web/assets/{asset.name}",
         "read_only": True, "bind": {"create_host_path": False}}
    ]}}}
    for app in apps:
        service = output("docker", "inspect", "--format", '{{index .Config.Labels "com.docker.compose.service"}}', app)
        log = json.loads(output("docker", "inspect", "--format", "{{json .HostConfig.LogConfig}}", app))
        override["services"].setdefault(service, {})["logging"] = {
            "driver": log["Type"], "options": log["Config"],
        }
    with tempfile.TemporaryDirectory(prefix="ab-compose-rollback-") as directory:
        path = Path(directory) / "retained-web.json"
        write(path, override)
        command = command + ["-f", path]
        check_compose_budgets(command, env)
        subprocess.run(command + ["up", "-d", "--no-deps", "--pull", "never", "api", "worker", "edge"],
                       env=env, check=True, stdout=sys.stderr)
    return {"operation": "rollback", "rollback_from_asset": asset.name,
            "rollback_from_sha256": digest(successor / "release-manifest.json"), "database_container": database[0]}


def compose(root, manifest, env_file, project, operation, rollback_from=None, journal_logs=False,
            admin_args=None, app=False, smtp=False, invite_key=False):
    require(NAME.fullmatch(project), "invalid Compose project name")
    require(bool(admin_args) == (operation == "admin"), "compose admin requires --api-command and arguments")
    if admin_args:
        require(admin_args[0] in ("bootstrap-user", "register-root", "account-reset"),
                "unsupported administrative API command")
    require(set(manifest["images"]) == {"app", "postgres"}, "release has no Compose image pair")
    env = os.environ | {"AB_IMAGE": manifest["images"]["app"]["reference"],
                        "POSTGRES_IMAGE": manifest["images"]["postgres"]["reference"]}
    for image in manifest["images"].values():
        if operation == "load":
            subprocess.run(["docker", "load", "-i", root / image["archive"]], check=True,
                           stdout=subprocess.DEVNULL)
        require(image_identity(image["reference"]) == image["id"], "local image differs from the release")
    if operation == "load":
        return {"images": manifest["images"]}
    tools = "release/" + operations_path(manifest["files"])
    deploy = root / tools
    command = ["docker", "compose", "--project-name", project, "--env-file", env_file,
               "-f", deploy / "compose.yaml"]
    if f"{tools}/compose.accounts.yaml" in manifest["files"]:
        command.extend(["-f", deploy / "compose.accounts.yaml"])
    if smtp:
        require(f"{tools}/compose.smtp.yaml" in manifest["files"],
                "release has no Compose SMTP key configuration")
        command.extend(["-f", deploy / "compose.smtp.yaml"])
    if invite_key:
        require(f"{tools}/compose.invites.yaml" in manifest["files"],
                "release has no Compose invite key configuration")
        command.extend(["-f", deploy / "compose.invites.yaml"])
    if app:
        require(f"{tools}/compose.app.yaml" in manifest["files"],
                "release has no Compose App ingress configuration")
        command.extend(["-f", deploy / "compose.app.yaml"])
    if rollback_from:
        check_compose_budgets(command, env)
        return compose_rollback(root, manifest, rollback_from, command, env)
    if journal_logs:
        require(f"{tools}/compose.journald.yaml" in manifest["files"],
                "release has no Compose journal policy")
        command.extend(["-f", deploy / "compose.journald.yaml"])
    if operation in ("config", "db", "migrate", "up", "admin"):
        check_compose_budgets(command, env)
    if operation == "config":
        return {"operation": operation, "output": None}
    operations = {"db": ["up", "-d", "--pull", "never", "db"],
                  "admin": ["run", "--rm", "-T", "--no-deps", "migrate", "/opt/audiobook/bin/audiobook-api",
                            *(admin_args or ())],
                  "migrate": ["run", "--rm", "--no-deps", "migrate"],
                  "up": ["up", "-d", "--pull", "never", "api", "worker", "edge"],
                  "down": ["down"], "ps": ["ps", "--format", "json"]}
    result = subprocess.run(command + operations[operation], check=True, env=env, text=True,
                            stdout=subprocess.PIPE if operation == "ps" else sys.stderr)
    return {"operation": operation, "output": result.stdout}


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    cmd = parser.add_subparsers(dest="action", required=True)
    make = cmd.add_parser("create")
    make.add_argument("root", type=Path)
    make.add_argument("--release-id", required=True)
    make.add_argument("--previous")
    make.add_argument("--image", nargs=3, action="append", default=[], metavar=("NAME", "REF", "ARCHIVE"))
    make.add_argument("--input-provenance", type=Path)
    retain = cmd.add_parser("retain-previous-web", help="stage the pinned predecessor's primary Web assets before packing")
    retain.add_argument("root", type=Path)
    retain.add_argument("previous_root", type=Path)
    retain.add_argument("--previous-id", required=True)
    for action in ("verify", "install-native", "compose"):
        sub = cmd.add_parser(action)
        sub.add_argument("root", type=Path)
        if action == "install-native":
            sub.add_argument("directory", type=Path)
            sub.add_argument("--rollback-from", type=Path, help="retain the compatible successor's Web assets on rollback")
        if action == "compose":
            sub.add_argument("operation", choices=("load", "config", "db", "migrate", "admin", "up", "rollback", "down", "ps"))
            sub.add_argument("--env-file", type=Path, required=True)
            sub.add_argument("--project", required=True)
            sub.add_argument("--rollback-from", type=Path, help="retain the compatible successor's Web assets on rollback")
            sub.add_argument("--journal-logs", action="store_true", help="use the host journal for Compose service output")
            sub.add_argument("--smtp", action="store_true", help="mount the SMTP credential key for API and worker")
            sub.add_argument("--invite-key", action="store_true", help="mount the persistent invite key for the API")
            sub.add_argument("--app", action="store_true", help="enable the enrolled App mTLS listener")
            sub.add_argument("--api-command", nargs=argparse.REMAINDER,
                             help="for admin: pass the API command and its arguments last")
    args = parser.parse_args()
    try:
        root = args.root.resolve(strict=True)
        if args.action == "retain-previous-web":
            retain_previous_web(root, args.previous_root.resolve(strict=True), args.previous_id)
            result = json_file(root / "previous-web.json")
        elif args.action == "create":
            manifest = create(root, args.release_id, args.previous, args.image,
                              json_file(args.input_provenance) if args.input_provenance else None)
            path = root / "release-manifest.json"
            with path.open("x") as stream:
                json.dump(manifest, stream, ensure_ascii=False, indent=2, sort_keys=True)
                stream.write("\n")
            result = {"release_id": manifest["release_id"], "candidate_sha256": digest(path)}
        else:
            manifest = verify(root)
            result = {"release_id": manifest["release_id"],
                      "candidate_sha256": digest(root / "release-manifest.json")}
            if args.action == "install-native":
                added = native(root, manifest, args.directory.absolute(),
                               args.rollback_from.resolve(strict=True) if args.rollback_from else None)
                if added:
                    result["rollback_from_asset"] = added
            elif args.action == "compose":
                require((args.operation == "rollback") == bool(args.rollback_from),
                        "Compose rollback requires --rollback-from")
                require(not (args.rollback_from and args.journal_logs), "Compose rollback keeps the running log policy")
                result.update(compose(root, manifest, args.env_file, args.project, args.operation,
                                      args.rollback_from.resolve(strict=True) if args.rollback_from else None,
                                      args.journal_logs, args.api_command, args.app, args.smtp, args.invite_key))
        print(json.dumps({"state": "ok", "operation": args.action} | result))
    except (ValueError, KeyError, TypeError, OSError, StopIteration, subprocess.SubprocessError) as error:
        print(json.dumps({"state": "failed", "operation": args.action, "diagnostic": str(error)}))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
