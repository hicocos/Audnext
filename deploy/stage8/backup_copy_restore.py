#!/usr/bin/env python3
"""Plan and materialize hard-link aliases in a stopped, disposable format-2 restore."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import tempfile


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def snapshot(root):
    result = {}
    for path in sorted(root.rglob("*")):
        name = path.relative_to(root).as_posix()
        info = path.lstat()
        mode = stat.S_IMODE(info.st_mode)
        entry = {"mode": mode, "allocated_bytes": info.st_blocks * 512, "device": info.st_dev,
                 "inode": info.st_ino, "nlink": info.st_nlink}
        if stat.S_ISDIR(info.st_mode):
            entry.update(type="directory")
        else:
            require(stat.S_ISREG(info.st_mode), f"non-regular payload: {name}")
            entry.update(type="file", size_bytes=info.st_size, sha256=digest(path))
        result[name] = entry
    return result


def topology(entries):
    groups = {}
    for name, entry in entries.items():
        if entry["type"] == "file":
            groups.setdefault((entry["device"], entry["inode"]), []).append(name)
    for members in groups.values():
        require(all(entries[name]["nlink"] == len(members) for name in members),
                f"hard link outside this tree: {members}")
    return sorted(sorted(names) for names in groups.values() if len(names) > 1)


def manifest_entries(entries):
    keys = ("type", "mode", "size_bytes", "sha256")
    return {name: {key: entry[key] for key in keys if key in entry} for name, entry in entries.items()}


def load_bundle(bundle):
    data = json.loads((bundle / "manifest.json").read_text())
    require(data["format"] == 2 and data.get("release"), "requires a verified release-bound format-2 backup")
    return data


def make_plan(bundle, staging, entries=None):
    data = load_bundle(bundle)
    require(not staging.is_relative_to(bundle) and not bundle.is_relative_to(staging) and
            staging.is_dir() and staging.stat().st_mode & 0o077 == 0,
            "staging must be a separate private, stopped restore")
    source = snapshot(bundle)
    source.pop("manifest.json")
    require(manifest_entries(source) == data["entries"] and topology(source) == data["hardlinks"],
            "original backup does not match its format-2 manifest")
    if entries is None:
        entries = snapshot(staging)
    expected = {name: entry for name, entry in data["entries"].items() if name != "database.dump"}
    require(manifest_entries(entries) == expected and topology(entries) == data["hardlinks"],
            "staging must match the original restored payload and link groups")
    originals = {(entry["device"], entry["inode"]) for entry in source.values()}
    require(not originals.intersection((e["device"], e["inode"]) for e in entries.values()),
            "staging shares an inode with the original backup")
    volume = staging.stat()
    require(all(e["device"] == volume.st_dev for e in entries.values()), "staging spans devices")
    unit = os.statvfs(staging).f_frsize
    groups = []
    for keeper, *aliases in data["hardlinks"]:
        size = entries[keeper]["size_bytes"]
        groups.append({"keep": keeper, "copy": aliases, "size_bytes_per_copy": size,
                       "allocated_bytes_before": entries[keeper]["allocated_bytes"],
                       "allocated_bytes_per_copy_budget": round_bytes(size, unit),
                       "sha256": entries[keeper]["sha256"], "mode": entries[keeper]["mode"]})
    require(groups, "backup has no hard-link groups to materialize")
    return {"bundle_id": data["bundle_id"], "manifest_sha256": digest(bundle / "manifest.json"),
            "staging": str(staging), "staging_root": [volume.st_dev, volume.st_ino],
            "groups": groups, "block_bytes": unit,
            "additional_logical_bytes": 0,
            "additional_unique_file_bytes": sum(len(g["copy"]) * g["size_bytes_per_copy"] for g in groups),
            "additional_allocated_bytes_budget": sum(len(g["copy"]) * g["allocated_bytes_per_copy_budget"]
                                                     for g in groups)}


def round_bytes(size, unit):
    return (size + unit - 1) // unit * unit


def space(bundle, parent, role, max_sql_bytes, margin_bytes):
    data = load_bundle(bundle)
    volume = os.statvfs(parent)
    unit = volume.f_frsize
    aliases = {name for group in data["hardlinks"] for name in group[1:]}
    all_entries = data["entries"]
    if role == "media":
        all_entries = {p: e for p, e in all_entries.items() if p == "media" or p.startswith("media/")}
    if role in ("staging", "target"):
        all_entries = {p: e for p, e in all_entries.items() if p != "database.dump"}
    if role in ("target", "media"):
        require(not aliases, f"{role} requires the verified derived bundle")
    retained = {p: e for p, e in all_entries.items() if role != "staging" or p not in aliases}
    payload = sum(round_bytes(e["size_bytes"], unit) if e["type"] == "file" else unit
                  for e in retained.values())
    copy_delta = sum(round_bytes(all_entries[p]["size_bytes"], unit) for p in aliases) if role == "staging" else 0
    sql = round_bytes(max_sql_bytes, unit) if role in ("staging", "target") else 0
    # The restore's temporary SQL is gone before materialization begins.
    fixed = (2 * unit + round_bytes((bundle / "manifest.json").stat().st_size, unit)
             if role == "derived" else unit)
    minimum = payload + max(sql, copy_delta) + fixed + margin_bytes
    minimum_inodes = len(retained) + (len(aliases) if role == "staging" else 0) + 3
    available = volume.f_bavail * unit
    return {"role": role, "volume": str(parent), "device": parent.stat().st_dev, "block_bytes": unit,
            "payload_budget_bytes": payload, "root_and_manifest_budget_bytes": fixed,
            "materialization_budget_bytes": copy_delta, "max_sql_bytes": max_sql_bytes,
            "sql_budget_bytes": sql, "margin_bytes": margin_bytes, "required_bytes": minimum,
            "available_bytes": available, "required_inodes": minimum_inodes,
            "available_inodes": volume.f_favail, "inode_accounting": bool(volume.f_files),
            "fits": available >= minimum and (not volume.f_files or volume.f_favail >= minimum_inodes)}


def verify_media(bundle, media):
    data = load_bundle(bundle)
    require(data["hardlinks"] == [], "verify-media requires a verified derived bundle")
    seen = snapshot(media)
    expected = {name.removeprefix("media/"): entry for name, entry in data["entries"].items()
                if name.startswith("media/")}
    require(stat.S_IMODE(media.stat().st_mode) == data["entries"]["media"]["mode"] and
            manifest_entries(seen) == expected and topology(seen) == [],
            "runtime media differs from the derived inventory")
    for path in [*(media / name for name in reversed(seen)), media, media.parent]:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)
    return {"bundle_id": data["bundle_id"], "verified_media": str(media), "entries": seen}


def extended_attributes(path):
    return {name: os.getxattr(path, name) for name in os.listxattr(path)}


def split_alias(path, spec):
    before = path.stat()
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".ab-alias-", delete=False) as handle:
        temporary = Path(handle.name)
        try:
            with path.open("rb") as source:
                shutil.copyfileobj(source, handle, length=1024 * 1024)
            handle.flush()
            if (temporary.stat().st_uid, temporary.stat().st_gid) != (before.st_uid, before.st_gid):
                os.chown(temporary, before.st_uid, before.st_gid)
            shutil.copystat(path, temporary, follow_symlinks=False)
            now = temporary.stat()
            require(now.st_size == spec["size_bytes_per_copy"] and digest(temporary) == spec["sha256"]
                    and stat.S_IMODE(now.st_mode) == spec["mode"] and
                    (now.st_uid, now.st_gid, now.st_mtime_ns) == (before.st_uid, before.st_gid, before.st_mtime_ns)
                    and extended_attributes(temporary) == extended_attributes(path), f"copy differs: {path}")
            os.fsync(handle.fileno())
            require((path.stat().st_dev, path.stat().st_ino) == (before.st_dev, before.st_ino),
                    f"alias changed during the stopped operation: {path}")
            os.replace(temporary, path)
            descriptor = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)
        finally:
            temporary.unlink(missing_ok=True)


def apply(bundle, staging, plan, reserve):
    before = snapshot(staging)
    require(plan == make_plan(bundle, staging, before), "reviewed plan differs from live staging or backup")
    volume = os.statvfs(staging)
    copies = sum(len(group["copy"]) for group in plan["groups"])
    require(volume.f_bavail * volume.f_frsize >= plan["additional_allocated_bytes_budget"] + reserve,
            "staging has insufficient space for copies and the requested reserve")
    require(not volume.f_files or volume.f_favail >= copies + 1, "staging has insufficient free inodes")
    for group in plan["groups"]:
        for name in group["copy"]:
            split_alias(staging / name, group)
    after = snapshot(staging)
    require(topology(after) == [] and manifest_entries(after) == manifest_entries(before),
            "materialized payload or topology differs")
    for group in plan["groups"]:
        keeper = group["keep"]
        require(after[keeper]["inode"] == before[keeper]["inode"], f"keeper changed: {keeper}")
        require(all(after[name]["inode"] != before[name]["inode"] for name in group["copy"]),
                "alias was not replaced")
    return {"plan": plan, "before": before, "after": after, "remaining_hardlinks": []}


def nonnegative(text):
    value = int(text)
    if value < 0:
        raise argparse.ArgumentTypeError("must be nonnegative")
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    for action in ("plan", "apply", "space", "verify-media"):
        cmd = sub.add_parser(action)
        cmd.add_argument("bundle", type=Path)
        cmd.add_argument("directory", type=Path)
        if action == "apply":
            cmd.add_argument("--quiesced", action="store_true", required=True,
                             help="confirm staging applications and external filesystem writers are stopped")
            cmd.add_argument("--approved-plan", required=True, type=Path)
            cmd.add_argument("--reserve-bytes", required=True, type=nonnegative)
        if action == "space":
            cmd.add_argument("--role", required=True, choices=["staging", "derived", "target", "media"])
            cmd.add_argument("--max-sql-bytes", required=True, type=nonnegative)
            cmd.add_argument("--margin-bytes", required=True, type=nonnegative)
    args = parser.parse_args()
    try:
        bundle, directory = args.bundle.resolve(strict=True), args.directory.resolve(strict=True)
        if args.action == "plan":
            result = make_plan(bundle, directory)
        elif args.action == "apply":
            result = apply(bundle, directory, json.loads(args.approved_plan.read_text()), args.reserve_bytes)
        elif args.action == "space":
            result = space(bundle, directory, args.role, args.max_sql_bytes, args.margin_bytes)
        else:
            result = verify_media(bundle, directory)
        print(json.dumps(result, indent=2, ensure_ascii=False))
        return 0 if result.get("fits", True) else 1
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    raise SystemExit(main())
