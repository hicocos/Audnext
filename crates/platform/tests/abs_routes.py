"""Reader audiobook HTTP surface from ABS 2.39.0 (59fedc7ebd3f1b623a335ec14736de6f6d8c0331).
Optional episode parameters are absent on book requests. The administration,
shared collection writes, public shares, podcast and ebook APIs are excluded.
"""
import json
import re
from uuid import uuid4

from backend_support import REPO


OFFICIAL = """\
GET /api/libraries
GET /api/libraries/:id
GET /api/libraries/:id/items
GET /api/libraries/:id/series
GET /api/libraries/:id/series/:seriesId
GET /api/libraries/:id/collections
GET /api/libraries/:id/playlists
GET /api/libraries/:id/personalized
GET /api/libraries/:id/filterdata
GET /api/libraries/:id/search
GET /api/libraries/:id/stats
GET /api/libraries/:id/authors
GET /api/libraries/:id/narrators
GET /api/libraries/:id/download
POST /api/items/batch/get
GET /api/items/:id
GET /api/items/:id/download
GET /api/items/:id/cover
POST /api/items/:id/play
GET /api/items/:id/file/:fileid
GET /api/items/:id/file/:fileid/download
GET /api/users/:id/listening-sessions
GET /api/users/:id/listening-stats
GET /api/collections
GET /api/collections/:id
POST /api/playlists
GET /api/playlists
GET /api/playlists/:id
PATCH /api/playlists/:id
DELETE /api/playlists/:id
POST /api/playlists/:id/item
DELETE /api/playlists/:id/item/:libraryItemId
POST /api/playlists/:id/batch/add
POST /api/playlists/:id/batch/remove
POST /api/playlists/collection/:collectionId
GET /api/me
GET /api/me/sessions
DELETE /api/me/sessions/:id
GET /api/me/progress
GET /api/me/bookmarks
GET /api/me/bookmarks/:libraryItemId
GET /api/me/listening-sessions
GET /api/me/item/listening-sessions/:libraryItemId
GET /api/me/listening-stats
GET /api/me/progress/:id/remove-from-continue-listening
GET /api/me/progress/:id
PATCH /api/me/progress/batch/update
PATCH /api/me/progress/:libraryItemId
DELETE /api/me/progress/:id
POST /api/me/item/:id/bookmark
PATCH /api/me/item/:id/bookmark
DELETE /api/me/item/:id/bookmark/:time
PATCH /api/me/password
GET /api/me/items-in-progress
GET /api/me/series/:id/remove-from-continue-listening
GET /api/me/series/:id/readd-to-continue-listening
GET /api/me/stats/year/:year
GET /api/authors/:id
GET /api/authors/:id/image
GET /api/series/:id
POST /api/session/local
POST /api/session/local-all
GET /api/session/:id
POST /api/session/:id/sync
POST /api/session/:id/close
GET /api/search/covers
GET /api/search/books
GET /api/search/authors
GET /api/search/chapters
GET /api/search/providers
POST /api/authorize
GET /public/session/:id/track/:index
GET /hls/:stream/:file
GET /status
GET /ping
GET /healthcheck
POST /login
POST /auth/refresh
POST /logout
"""
EXTRA = ("GET /", "GET /api/session/:id/track/:index")


def pattern(op):
    return re.sub(r":[A-Za-z0-9_]+|\{[^}]+\}", "*", op)


def check_routes(client):
    spec = json.loads((REPO/"api/audiobookshelf.openapi.json").read_text())
    expected = {pattern(op) for op in [*OFFICIAL.splitlines(), *EXTRA]}
    actual = set()
    probe_id = str(uuid4())
    for path, definition in spec["paths"].items():
        target = "/abs"+re.sub(r"\{[^}]+\}", probe_id, path)
        if "get" in definition:
            assert "head" in definition, path
        for verb, operation in definition.items():
            if verb not in ("get","head","post","patch","delete","put"):
                continue
            if verb != "head":
                actual.add(pattern(verb.upper()+" "+path))
            if path in ("/","/status","/ping","/healthcheck"):
                code = 200
            elif path == "/login":
                code = 422
            elif path.startswith(("/public/", "/hls/")):
                code = 404
                client.raw(target,"bad",method=verb.upper(),status=401)
            else:
                code = 401
            client.raw(target,method=verb.upper(),status=code,body={} if path=="/login" else None)
    assert actual==expected, (actual-expected, expected-actual)
    print(f"ABS 2.39.0: {len(OFFICIAL.splitlines())} reader operations plus {len(EXTRA)} local operations and all HEAD routes checked")
