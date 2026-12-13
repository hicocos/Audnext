#!/usr/bin/env python3
"""Read the locked ABS 2.38.0 audiobook API into a credential-free migration bundle."""
import argparse
import http.client
import json
from pathlib import Path
import sys
from urllib.parse import urlsplit
from uuid import UUID

VERSION = "2.38.0"


def request(origin, route, token=None, *, method="GET", body=None, expected=200):
    url = urlsplit(origin)
    if (url.scheme not in ("http", "https") or not url.hostname or url.username
            or url.path not in ("", "/") or url.query or url.fragment):
        raise ValueError("use a plain HTTP(S) origin")
    connection = (http.client.HTTPSConnection if url.scheme == "https"
                  else http.client.HTTPConnection)(url.hostname, url.port, timeout=15)
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    try:
        connection.request(method, route, json.dumps(body) if body is not None else None, headers)
        response = connection.getresponse()
        data = response.read(16 * 1024**2 + 1)
        if response.status != expected or len(data) > 16 * 1024**2:
            raise ValueError(f"{method} {route}: status {response.status}, {len(data)} bytes")
        return json.loads(data) if data and response.getheader("Content-Type", "").startswith("application/json") else None
    finally:
        connection.close()


def fields(obj, names):
    return {name: obj[name] for name in names.split() if name in obj}


def ident(value):
    return str(UUID(value))


def paged(get, route, key, *, limit="limit"):
    separator = "&" if "?" in route else "?"
    result = []
    for page in range(101):
        raw = get(f"{route}{separator}{limit}=100&page={page}")
        rows = raw[key]
        result.extend(rows)
        if len(result) >= raw["total"]:
            if len(result) != raw["total"]:
                raise ValueError("source changed during pagination")
            return result
        if not rows:
            break
    raise ValueError("source pagination incomplete or above limit")


class Projection:
    """Track unsupported field names without retaining their values."""

    def __init__(self):
        self.excluded = {}

    def record(self, kind, obj, names, provenance=""):
        selected = fields(obj, names)
        for key in sorted(obj):
            if key not in selected:
                private = any(marker in key.lower() for marker in
                              ("token", "password", "pash", "cookie", "email", "openid", "device", "session", "apikey"))
                self.excluded[(kind, key)] = ("credential_or_private_source_state" if private
                                               else "outside_supported_target_projection")
            elif key in provenance.split():
                self.excluded[(kind, key)] = "source_context_only"
        return selected

    def value(self):
        return [{"objectType": kind, "field": key, "reason": reason}
                for (kind, key), reason in sorted(self.excluded.items())]


def book(raw, project):
    media = raw["media"]
    item = project.record("book", raw,
                          "id libraryId folderId relPath isFile isMissing isInvalid oldLibraryItemId media",
                          "oldLibraryItemId")
    item["media"] = project.record("media", media, "id duration tags metadata tracks chapters")
    meta = media["metadata"]
    item["media"]["metadata"] = project.record(
        "bookMetadata", meta,
        "title subtitle description narrators publisher language isbn asin publishedYear publishedDate explicit abridged authors series",
        "subtitle publisher language isbn asin publishedYear publishedDate explicit abridged")
    for key in ("authors", "series"):
        item["media"]["metadata"][key] = [
            project.record(key, row, "id name sequence", "id sequence") for row in meta.get(key, [])]
    item["media"]["tracks"] = [
        project.record("track", row, "index startOffset duration title metadata", "title")
        | {"metadata": project.record("trackFile", row["metadata"], "relPath size")}
        for row in media["tracks"]
    ]
    item["media"]["chapters"] = [
        project.record("chapter", row, "id title start end", "id") for row in media.get("chapters", [])]
    return item


def export(origin, token, instance, libraries=()):
    def get(route):
        return request(origin, route, token)

    version = get("/status")["serverVersion"]
    if version != VERSION:
        raise ValueError("expected ABS " + VERSION)
    wanted = {ident(value) for value in libraries}
    project = Projection()
    catalog = []
    items = []
    for row in get("/api/libraries")["libraries"]:
        if row["mediaType"] != "book" or (wanted and row["id"] not in wanted):
            continue
        library = project.record("library", row, "id name mediaType lastScan lastScanVersion folders",
                                 "name lastScanVersion")
        library["folders"] = [project.record("folder", folder, "id fullPath libraryId addedAt", "fullPath addedAt") for folder in row["folders"]]
        catalog.append(library)
        for item in paged(get, f"/api/libraries/{ident(row['id'])}/items", "results"):
            items.append(book(get(f"/api/items/{ident(item['id'])}?expanded=1"), project))
    if not catalog or (wanted and wanted != {row["id"] for row in catalog}):
        raise ValueError("selected audiobook library is absent")
    if len(items) > 10000:
        raise ValueError("too many books in one bundle")
    item_ids = {row["id"] for row in items}
    media_ids = {row["media"]["id"] for row in items}
    users = []
    for summary in get("/api/users")["users"]:
        uid = ident(summary["id"])
        detail = get(f"/api/users/{uid}")
        user = project.record("user", detail, "id username type isActive mediaProgress bookmarks", "username")
        user["mediaProgress"] = [
            project.record("progress", row,
                           "id userId libraryItemId mediaItemId mediaItemType duration currentTime progress isFinished hideFromContinueListening ebookLocation ebookProgress lastUpdate startedAt finishedAt episodeId",
                           "progress hideFromContinueListening ebookLocation ebookProgress startedAt finishedAt episodeId")
                                 for row in detail["mediaProgress"]
                                 if row.get("libraryItemId") in item_ids or row.get("mediaItemId") in media_ids]
        user["bookmarks"] = [project.record("bookmark", row, "libraryItemId time title createdAt") for row in detail["bookmarks"]
                             if row.get("libraryItemId") in item_ids]
        sessions = paged(get, f"/api/users/{uid}/listening-sessions", "sessions", limit="itemsPerPage")
        user["listeningSessions"] = [
            project.record("listeningSession", row, "id userId libraryItemId bookId libraryId mediaType timeListening startedAt updatedAt", "startedAt")
            for row in sessions if row.get("libraryItemId") in item_ids]
        users.append(user)
    return {"format": 1, "serverVersion": version, "sourceInstance": ident(instance),
            "libraries": sorted(catalog, key=lambda row: row["id"]),
            "items": sorted(items, key=lambda row: row["id"]),
            "users": sorted(users, key=lambda row: row["id"]),
            "fieldsExcluded": project.value()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--origin", required=True)
    parser.add_argument("--instance", required=True, help="persistent UUID assigned to this ABS source")
    parser.add_argument("--token-file", type=Path, required=True)
    parser.add_argument("--library", action="append", default=[])
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        data = export(args.origin, args.token_file.read_text().strip(), args.instance, args.library)
        with args.output.open("x", encoding="utf-8") as output:
            json.dump(data, output, ensure_ascii=False, indent=2)
            output.write("\n")
    except (OSError, KeyError, ValueError, http.client.HTTPException) as error:
        print(f"ABS export failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
