"""Catalog contracts and optional latency measurements on synthetic, isolated data.

After cargo build --locked, run python3 crates/platform/tests/catalog.py.
For a larger run, pass --books 12000 --tracks 6 --runs 9 with a release build.
"""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import secrets
import statistics
import tempfile
import threading
import time
from urllib.parse import urlencode
import uuid

from backend_support import BIN, Client, cluster, run, server


def seed(sql, books, tracks):
    sql(f"""
    CREATE TEMP TABLE dataset AS
      SELECT n,md5('item' || n)::uuid AS item_id, md5('version'||n)::uuid AS version_id,
             '山海 '||lpad(n::text,7,'0')||' 演义' AS title,
             md5('library'||(n%3))::uuid AS library_id,md5('root'||(n%3))::uuid AS root_id,
             '作家'||(n%1200) AS author,'演播'||(n%160) AS narrator,
             '丛书'||(n/12) AS series
      FROM generate_series(1,{books}) n;
    INSERT INTO libraries(library_id,name,availability) SELECT DISTINCT library_id,library_id::text,'online' FROM dataset;
    INSERT INTO library_roots(library_id,root_id,absolute_path,device,inode,marker,availability)
      SELECT DISTINCT library_id,root_id,'/library/'||root_id,'0','1',root_id,'online' FROM dataset;
    INSERT INTO library_grants(library_id,user_id,can_read,can_manage)
      SELECT DISTINCT library_id,user_id,true,true FROM dataset CROSS JOIN users WHERE username='trial' AND library_id<>md5('library2')::uuid ON CONFLICT(library_id,user_id) DO UPDATE SET can_read=true,can_manage=true;
    INSERT INTO catalog_items(item_id,library_id,title,title_key,search_fields,metadata,availability,hidden)
      SELECT item_id,library_id,title,title,ARRAY[title,author,narrator,series],
             jsonb_build_object('fields', jsonb_build_object('title',title,'authors',ARRAY[author],'narrators',ARRAY[narrator],'series',ARRAY[series],'description',repeat('测试',30)),'sources','{{}}'::jsonb),
             'available',n%100=0 FROM dataset;
    INSERT INTO named_entities(kind,name)
      SELECT DISTINCT 'authors',author FROM dataset UNION SELECT DISTINCT 'narrators',narrator FROM dataset UNION SELECT DISTINCT 'series',series FROM dataset;
    INSERT INTO item_entities(item_id,entity_id,volume)
      SELECT i.item_id,e.entity_id,NULL::integer FROM dataset i JOIN named_entities e ON e.name=i.author
      UNION ALL SELECT i.item_id,e.entity_id,NULL FROM dataset i JOIN named_entities e ON e.name=i.narrator
      UNION ALL SELECT i.item_id,e.entity_id,(n%12)+1 FROM dataset i JOIN named_entities e ON e.name=i.series;
    INSERT INTO media_versions(item_id,version_id,duration_ms,signature,created_at)
      SELECT item_id,version_id,{tracks * 60000},sha256(uuid_send(version_id)),now()-n*interval '1 minute' FROM dataset;
    UPDATE catalog_items i SET version_id=d.version_id FROM dataset d WHERE i.item_id=d.item_id;
    INSERT INTO media_contents(sha256,size_bytes,snapshot_installed)
      SELECT sha256(uuid_send(version_id)||int4send(num)),300,true FROM dataset CROSS JOIN generate_series(1,{tracks}) num;
    INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,label,stream_index,sha256,size_bytes)
      SELECT version_id,num,(num-1)*60000,60000,'第'||num||'集',0,sha256(uuid_send(version_id)||int4send(num)),300 FROM dataset CROSS JOIN generate_series(1,{tracks}) num;
    INSERT INTO scan_locations(library_id,root_id,relative_path,item_id,version_id,files,state)
      SELECT library_id,root_id,title,item_id,version_id,'[]',CASE WHEN n%71=0 THEN 'missing' ELSE 'available' END FROM dataset;
    INSERT INTO user_progress (user_id,item_id,position,revision)
      SELECT user_id,item_id,jsonb_build_object('media_version_id',version_id,'book_ms',1000,
             'track_id',t.track_id,'track_ms',1000),1
      FROM dataset JOIN media_tracks t USING(version_id) CROSS JOIN users WHERE t.ordinal=1 AND n%17=0;
    INSERT INTO user_completion(user_id,item_id,completed,revision)
      SELECT user_id,item_id,true,1 FROM dataset CROSS JOIN users WHERE n%34=0;
    UPDATE builtin_plugins SET enabled=true WHERE id='audiobookshelf';
    """)
    sql("VACUUM (ANALYZE);", "-U", "postgres")


def exercise_pages(client, sql, token, abs_token):
    def get(path, status=200):
        return client.request("/api/v1/" + path, token, status=status)

    def items(**params):
        return get("items?" + urlencode(params))

    def pages(limit, **params):
        result = []
        cursor = None
        while True:
            if cursor:
                params["cursor"] = cursor
            page = items(limit=limit, **params)
            result += page["items"]
            assert len(page["items"]) <= limit and len(result) <= 120
            cursor = page["next_cursor"]
            if not cursor:
                return result

    def numbered(path, total, limit, **params):
        # Switching the display flag must preserve both membership and the opaque cursor.
        cursor = {}
        pages = (total + limit - 1) // limit
        for number in range(1, max(1, pages) + 1):
            url = path + "?" + urlencode(dict(limit=limit, **params, **cursor))
            page = get(url + "&include_total=true")
            assert page.pop("total_pages") == pages, (path, params, number, page.keys())
            assert page.pop("current_page", None) == (number if total else None)
            assert len(page["items"]) == min(limit, total - limit * (number - 1))
            assert bool(page["next_cursor"]) == (number < pages)
            assert page == get(url)
            cursor = dict(cursor=page["next_cursor"])

    library = sql("SELECT md5('library0')::uuid")
    other = sql("SELECT md5('library2')::uuid")
    author = sql("SELECT entity_id FROM named_entities WHERE name='作家3'")
    narrator = sql("SELECT entity_id FROM named_entities WHERE name='演播3'")
    series = sql("SELECT entity_id FROM named_entities WHERE name='丛书0'")
    third = sql("SELECT md5('item3')::uuid")
    get("items?library_id=" + other, 404)
    get("items?sort=title&library_id=" + other, 404)
    assert not items(author_id=narrator)["items"]
    assert not items(sort="title", narrator_id=author)["items"]
    assert not items(sort="title", series_id=author)["items"]
    expected = [n for n in range(1, 100) if n % 3 != 2]
    numbered("items", 0, 12, q="0000002", sort="title")
    numbered("items", len(expected), 11, q="00000", sort="relevance", cards="true")
    numbered("items", len(expected), 13, q="00000")
    numbered("items", 7, 2, series_id=series, sort="volume")
    numbered("items", 33, 12, q="山海 00000", sort="title", library_id=library,
             availability="available", has_audio="true")
    numbered("discovery/entities", 0, 6, kind="authors", q="不存在的作家")
    for params in [{}, dict(sort="title"), dict(sort="relevance"), dict(sort="approximate")]:
        result = pages(13, q="00000", **params)
        assert [int(item["title"].split()[1]) for item in result] == expected
        assert not items(has_audio="false", **params)["items"]
        assert not items(q="0000100", **params)["items"]  # hidden
        assert not items(q="0000002", **params)["items"]  # unreadable library
        selected = items(cards="true", author_id=author, narrator_id=narrator, series_id=series, **params)
        assert [i["item_id"] for i in selected["items"]] == [third]
        assert selected["items"][0]["card"]["series_volume"] == 4
        assert selected["items"][0]["card"]["authors"] == ["作家3"]
        first = items(limit=1, **params)
        cursor = first["next_cursor"]
        for invalid in [cursor + "X", cursor.replace(".", "x", 1)]:
            get("items?" + urlencode(dict(params, cursor=invalid)), 400)
        get("items?" + urlencode(dict(params, cursor=cursor, library_id=library)), 400)
    # Force the indexed short-term path and its sparse fallback.
    for q in ["山", "山海", "作家"]:
        for scope in [{}, {"library_id": library}]:
            first = items(q=q, limit=9, sort="title", **scope)
            second = items(q=q, limit=9, sort="title", cursor=first["next_cursor"], **scope)
            assert first["items"] + second["items"] == items(limit=18, sort="title", **scope)["items"]
    for params in [{}, dict(sort="title"), dict(sort="title", q="山")]:
        first = items(limit=9, availability="available", **params)
        second = items(limit=9, availability="available", cursor=first["next_cursor"], **params)
        assert first["items"] + second["items"] == items(limit=18, availability="available", **params)["items"]
    assert not items(q="演义\n作家")["items"]  # never match across search fields
    volumes = pages(2, cards="true", series_id=series, sort="volume")
    assert [r["card"]["series_volume"] for r in volumes] == [2, 4, 5, 7, 8, 10, 11]
    assert items(q="山海 0000003 作家3", sort="relevance")["items"][0]["item_id"] == third
    assert items(q="山海-0000003", sort="title")["items"][0]["item_id"] == third
    assert not items(q="山海-0000003")["items"]  # literal punctuation
    assert not items(q="%")["items"]
    assert not items(q="zzzzzz", sort="approximate")["items"]

    # A missing scan location still belongs to the catalog but isn't playable.
    missing = sql("SELECT md5('item142')::uuid")
    assert missing in {i["item_id"] for i in items(availability="unavailable", limit=100)["items"]}
    assert get("items/" + missing)["status_reason"] == "missing"
    assert get("me/library-home")["counts"]["readable_items"] == int(sql(
        "SELECT count(*) FROM catalog_items i JOIN library_grants g USING(library_id) "
        "JOIN users u USING(user_id) WHERE u.username='trial' AND g.can_read AND NOT i.hidden"))
    def entities(status=200, **query):
        return get("discovery/entities?" + urlencode(query), status)

    # Compare multiple pages against the full visible group counts, including
    # sparse state filters, scoped cursors and an anchor that loses visibility.
    for kind, params in [
        ("authors", {}), ("authors", dict(q="作家1", library_id=library)),
        ("narrators", dict(availability="available")), ("series", dict(availability="unavailable")),
        ("authors", dict(availability="processing")),
    ]:
        state = params.get("availability")
        scan = {None: "true", "available": "l.state='available'", "unavailable": "l.state='missing'",
                "processing": "false"}[state]
        scope = f"i.library_id='{library}' AND e.name LIKE '%作家1%'" if "q" in params else "true"
        rows = sql(f"""SELECT e.entity_id,e.name,count(*) FROM named_entities e
                       JOIN item_entities a USING(entity_id) JOIN catalog_items i USING(item_id)
                       JOIN scan_locations l ON l.item_id=i.item_id
                       WHERE e.kind='{kind}' AND NOT i.hidden AND i.library_id<>'{other}'
                         AND {scan} AND {scope}
                       GROUP BY e.entity_id ORDER BY e.name COLLATE "C",e.entity_id""")
        expected = [dict(entity_id=entity, name=name, item_count=int(count))
                    for entity, name, count in (line.split("|") for line in rows.splitlines())]
        fetched, cursor = [], {}
        for number in range(1, 4):
            page = entities(kind=kind, limit=6, include_total="true", **params, **cursor)
            assert page["total_pages"] == (len(expected) + 5) // 6
            assert page.get("current_page") == (number if expected else None)
            fetched.extend(page["items"])
            if not page["next_cursor"]:
                break
            cursor = dict(cursor=page["next_cursor"])
        assert fetched == expected[:18]
        assert bool(page["next_cursor"]) == (len(expected) > 18)
    first = entities(kind="authors", limit=1)
    cursor = first["next_cursor"]
    entities(400, kind="narrators", cursor=cursor)
    entities(400, kind="authors", q="作家", cursor=cursor)
    entities(404, kind="authors", library_id=other)
    anchor = first["items"][0]["entity_id"]
    changed = sql(f"UPDATE catalog_items SET hidden=true WHERE NOT hidden AND item_id IN "
                  f"(SELECT item_id FROM item_entities WHERE entity_id='{anchor}') RETURNING item_id")
    assert not entities(kind="authors", cursor=cursor)["items"]
    sql("UPDATE catalog_items SET hidden=false WHERE item_id=ANY(:'ids'::uuid[])",
        "-v", "ids={" + ",".join(changed.splitlines()) + "}")
    assert get("me/continue?limit=10&preview=true")["items"]
    assert set(get("me/continue")) == {"items"}
    # Tied timestamps and null confirmation times must not change the count.
    sql("""INSERT INTO user_shelf(user_id,item_id,added_at)
           SELECT user_id,md5('item'||n)::uuid,now() FROM users CROSS JOIN generate_series(1,100)n
           WHERE username='trial'""")
    for recent in ("true", "false"):
        numbered("me/shelf", 66, 24, cards="true", recent=recent)
    sql("DELETE FROM user_shelf")
    first = get("me/continue?limit=1&include_total=true&preview=true")
    assert first["total_pages"] > 1 and first["current_page"] == 1
    second = get("me/continue?limit=1&include_total=true&preview=true&" +
                 urlencode(dict(cursor=first["next_cursor"])))
    assert second["total_pages"] == first["total_pages"] and second["current_page"] == 2
    for state in ("in_progress", "completed_history", "completed", "not_started"):
        assert items(sort="title", listening=state)["items"]

    path = "/abs/api/libraries/" + library
    for suffix in ("authors", "series"):
        for sort in ("name", "totalDuration", "addedAt", "numBooks", "lastBookAdded"):
            query = path + "/" + suffix + "?page=0&sort=" + sort
            page = client.request(query + "&limit=3", abs_token)
            assert page["total"] >= 3 and len(page["results"]) == 3
            for entity in page["results"]:
                assert entity["totalBooks"] == entity["numBooks"]
                assert entity["totalDuration"] > 0 and entity["addedAt"] <= entity["updatedAt"]
                if suffix == "series":
                    assert len(entity["books"]) == entity["numBooks"]
    for word in ("丛书1", "作家3", "山海", "演义\n作家", "not-a-match"):
        found = client.request(path + "/search?" + urlencode(dict(q=word, limit=3)), abs_token)
        assert set(found) == {"book", "series", "authors", "narrators", "genres", "tags"}
        assert all(len(group) <= 3 for group in found.values())
        assert all(row["libraryItem"]["libraryId"] == library for row in found["book"])
        if word in ("not-a-match", "演义\n作家"):
            assert not any(found.values())
        else:
            assert found["book"]
        if word == "丛书1":
            assert found["series"] and all(len(series["books"]) <= 6 for series in found["series"])
        if word == "作家3":
            assert found["authors"]
    for sort in ["title", "addedAt", "size", "media.duration", "media.metadata.authorName", "random"]:
        query = path + "/items?sort=" + sort
        first = client.request(query + "&limit=5", abs_token)
        second = client.request(query + "&limit=5&page=1", abs_token)
        combined = client.request(query + "&limit=10", abs_token)
        assert first["total"] == second["total"] == combined["total"]
        assert first["results"] + second["results"] == combined["results"]
        assert len({i["id"] for i in combined["results"]}) == 10
    expected_shelves = {}
    for label, predicate, order in [
        ("continue-listening", "NOT coalesce(c.completed,false) AND p.position IS NOT NULL AND l.state='available'",
         "p.last_confirmed_at DESC NULLS LAST"),
        ("recently-added", "true", "m.created_at DESC NULLS LAST"),
        ("listen-again", "c.completed AND l.state='available'", "p.last_confirmed_at DESC NULLS LAST"),
    ]:
        rows = sql(f"""SELECT i.item_id FROM catalog_items i
            JOIN scan_locations l ON l.item_id=i.item_id JOIN media_versions m ON m.version_id=i.version_id
            LEFT JOIN user_progress p ON p.item_id=i.item_id
            LEFT JOIN user_completion c ON c.item_id=i.item_id
            WHERE NOT i.hidden AND i.library_id='{library}' AND {predicate}
            ORDER BY {order},i.item_id""").splitlines()
        if rows:
            expected_shelves[label] = (len(rows), rows[:3])
    shelves = client.request(path + "/personalized?limit=3", abs_token)
    assert [s["id"] for s in shelves if s["id"] in expected_shelves] == list(expected_shelves)
    assert {"recent-series","newest-authors","discover"}.issubset({s["id"] for s in shelves})
    for shelf in shelves:
        assert 0<len(shelf["entities"])<=min(3,shelf["total"])
        if shelf["id"] not in expected_shelves:
            continue
        total, identifiers = expected_shelves[shelf["id"]]
        assert shelf["total"] == total and [b["id"] for b in shelf["entities"]] == identifiers
    sql(f"UPDATE library_grants SET can_play=false WHERE library_id='{library}'")
    restricted = client.request(path + "/personalized?limit=3", abs_token)
    assert restricted == [s for s in shelves if s["id"] in ("recently-added","recent-series","newest-authors")]
    sql(f"UPDATE library_grants SET can_play=true WHERE library_id='{library}'")
    print("Catalog visibility, search, cursor, progress, and ABS pagination passed")


def exercise_snapshots(client, sql, token, abs_token):
    """Whole-catalog filters and small detail lookups must agree on every state."""
    examples = [
        (1, "processing", "snapshot_unverified"),
        (3, "processing", "processing"),
        (4, "unavailable", "playback_unavailable"),
        (6, "available", "available"),
    ]
    change = """UPDATE media_contents c SET snapshot_installed={value}
                FROM media_tracks t WHERE t.version_id IN (md5('version1')::uuid, md5('version3')::uuid)
                AND t.ordinal=1 AND (t.sha256,t.size_bytes)=(c.sha256,c.size_bytes)"""
    sql(change.format(value="CASE WHEN t.version_id=md5('version1')::uuid THEN NULL ELSE FALSE END"))
    sql("""INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence)
           SELECT version_id,sha256,size_bytes,'MEDIA_GONE','verified_installation'
           FROM media_tracks WHERE version_id=md5('version4')::uuid AND ordinal=1""")
    root = "/api/v1/items"
    page = client.request(root + "?sort=title&limit=4", token)["items"]
    for book, (number, state, reason) in zip(page, examples, strict=True):
        assert book["title"].split()[1] == f"{number:07d}" and book["availability"] == state
        detail = client.request(root + "/" + book["item_id"], token)
        assert detail["availability"] == state and detail["status_reason"] == reason
        match = client.request(root + f"?q={number:07d}&availability={state}", token)
        assert match["items"] == [book]
        abs_book = client.request("/abs/api/items/" + book["item_id"] + "?expanded=1", abs_token)
        assert abs_book["isMissing"] == (state == "unavailable")
    library = sql("SELECT md5('library1')::uuid")
    prefix = f"/abs/api/libraries/{library}/"
    bad = page[2]["item_id"]
    # Check status in a limited list, an issue filter and a nested series card.
    for path in ("items?limit=10", "items?filter=issues&limit=10"):
        cards = client.request(prefix + path, abs_token)["results"]
        assert next(row for row in cards if row["id"] == bad)["isMissing"]
    result = client.request(prefix + "search?" + urlencode(dict(q="丛书0", limit=10)), abs_token)
    books = [row["libraryItem"] for row in result["book"]]
    nested = [book for row in result["series"] for book in row["books"]]
    for cards in (books, nested):
        assert next(row for row in cards if row["id"] == bad)["isMissing"]
        assert not next(row for row in cards if row["id"] == page[0]["item_id"])["isMissing"]
    sql("DELETE FROM version_snapshot_faults WHERE version_id=md5('version4')::uuid")
    sql(change.format(value="TRUE"))
    assert all(row["availability"] == "available"
               for row in client.request(root + "?availability=available&sort=title&limit=4", token)["items"])


def exercise_home(client, sql, token, abs_token):
    # Recent editions from the large library can fill the entire candidate
    # prefix. Four older titles here have tied editions, one has no recording.
    library = sql("INSERT INTO libraries(name) VALUES('Older books') RETURNING library_id")
    sql(f"""
        INSERT INTO library_grants(library_id,user_id,can_read) SELECT '{library}',user_id,true FROM users;
        INSERT INTO catalog_items(item_id,library_id,title,title_key,search_fields,metadata,availability,snapshot_only)
            SELECT md5('old'||n)::uuid,'{library}','Old'||n,'old'||n,'{{old}}','{{}}','available',true
            FROM generate_series(1,5)n;
        INSERT INTO media_versions(item_id,version_id,duration_ms,signature,created_at)
            SELECT md5('old'||n)::uuid,md5('edition'||n||t)::uuid,1000,sha256(uuid_send(md5('edition'||n||t)::uuid)),
                   CASE WHEN t=3 THEN now()-n*interval '1 second'
                        ELSE '2010-01-01'::timestamptz+n*interval '1 minute' END
            FROM generate_series(1,4)n CROSS JOIN generate_series(1,3)t;
        UPDATE catalog_items i SET version_id=md5('edition'||n||'3')::uuid FROM generate_series(1,4)n
        WHERE i.item_id=md5('old'||n)::uuid;
    """)
    home = client.request("/api/v1/me/library-home?library_id=" + library, token)
    assert home["counts"] == dict(readable_items=5, completed_items=0, in_progress_items=0)
    assert [row["title"] for row in home["recently_added"]] == ["Old4", "Old3", "Old2", "Old1"]
    assert all(row["first_media_version_at"].startswith("2010-") for row in home["recently_added"])
    shelves = client.request(f"/abs/api/libraries/{library}/personalized?limit=10", abs_token)
    assert len(shelves) == 1 and shelves[0]["total"] == 5
    assert [b["media"]["metadata"]["title"] for b in shelves[0]["entities"]] == [
        "Old4", "Old3", "Old2", "Old1", "Old5"]
    # A new edition must not displace a newly added title in a full page.
    home = client.request("/api/v1/me/library-home", token)
    assert len(home["recently_added"]) == 10
    assert all(row["library_id"] != library for row in home["recently_added"])
    endpoint = "/api/v1/me/library-home?recent_limit="
    grid = client.request(endpoint + "13", token)
    assert grid["counts"] == home["counts"] and grid["continue_series"] == home["continue_series"]
    assert grid["recently_added"][:10] == home["recently_added"]
    # The other library (n % 3 == 2) is inaccessible even when requesting extra books.
    assert [int(row["title"].split()[1]) for row in grid["recently_added"]] == [
        n for n in range(1, 20) if n % 3 != 2]
    scoped = client.request(endpoint + "2&library_id=" + library, token)
    assert [row["title"] for row in scoped["recently_added"]] == ["Old4", "Old3"]
    for invalid in ("0", "14", "-1", "invalid"):
        client.request(endpoint + invalid, token, status=400)
    # A recorded edition can still have no tracks. After finishing book 1,
    # skip book 2 (no tracks) and book 3 (pending snapshot), then try book 4.
    sql(f"""
        INSERT INTO named_entities(kind,name) VALUES ('series','Older series');
        INSERT INTO item_entities(item_id,entity_id,volume)
            SELECT md5('old'||n)::uuid,entity_id,n FROM named_entities CROSS JOIN generate_series(1,5)n
            WHERE kind='series' AND name='Older series';
        INSERT INTO media_contents(sha256,size_bytes,snapshot_installed)
            SELECT sha256(int8send(n)),100,n<>3 FROM generate_series(1,4)n WHERE n<>2;
        INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,stream_index,sha256,size_bytes)
            SELECT md5('edition'||n||'3')::uuid,1,0,1000,0,sha256(int8send(n)),100
            FROM generate_series(1,4)n WHERE n<>2;
        INSERT INTO user_completion(user_id,item_id,completed,revision)
            SELECT user_id,md5('old1')::uuid,true,1 FROM users WHERE username='trial';
        UPDATE library_grants SET can_play=true WHERE library_id='{library}';
    """)

    def shelf(expected, in_progress=0):
        state = client.request("/api/v1/me/library-home?library_id=" + library, token)
        assert state["counts"] == dict(readable_items=5, completed_items=1, in_progress_items=in_progress)
        assert [(row["title"], row["series_volume"]) for row in state["continue_series"]] == expected

    shelf([("Old4", 4)])
    sql("UPDATE media_contents SET snapshot_installed=true WHERE sha256=sha256(int8send(3::bigint))")
    shelf([("Old3", 3)])
    sql("""INSERT INTO user_progress(user_id,item_id,revision,position)
           SELECT user_id,md5('old3')::uuid,1,jsonb_build_object('media_version_id',version_id,
                  'track_id',track_id,'track_ms',100,'book_ms',100)
           FROM users CROSS JOIN media_tracks WHERE username='trial' AND version_id=md5('edition33')::uuid""")
    shelf([], 1)
    sql(f"UPDATE library_grants SET can_play=false WHERE library_id='{library}'")
    shelf([])
    # Leave only the main fixture's playing history for the ABS ordering test.
    sql("DELETE FROM user_progress WHERE item_id=md5('old3')::uuid")


def exercise_abs(client, sql, token, tracks):
    def get(path):
        return client.request("/abs/api/" + path, token)

    library = sql("SELECT md5('library0')::uuid")
    prefix = f"libraries/{library}"
    for kind in ("single", "multi", "none"):
        encoded = base64.b64encode(kind.encode()).decode()
        query = urlencode(dict(filter="tracks." + encoded, limit=3))
        page = get(prefix + "/items?" + query)
        assert bool(page["results"]) == (kind == ("single" if tracks == 1 else "multi"))
    sql("""
        UPDATE catalog_items SET overrides='{"tags":["主题标签"],"description":"A & B <C>"}',
            metadata=jsonb_set(metadata,'{bibliography}','{"genres":["主题类别"]}')
            WHERE item_id=md5('item9')::uuid;
        INSERT INTO media_versions(item_id,signature,duration_ms,created_at)
            VALUES(md5('item9')::uuid,sha256('older edition'),7000,'2015-01-01 00:00:00+00');
        INSERT INTO user_completion(user_id,item_id,completed,revision)
            SELECT user_id,md5('item3')::uuid,true,1 FROM users;
        INSERT INTO user_progress(user_id,item_id,position,revision,last_confirmed_at)
            SELECT user_id,i.item_id,jsonb_build_object('media_version_id',i.version_id,'book_ms',1000,
                   'track_id',t.track_id,'track_ms',1000),1,'2020-01-01'::timestamptz+n*interval '1 minute'
            FROM generate_series(4,30) n JOIN catalog_items i ON i.item_id=md5('item'||n)::uuid
                 JOIN media_tracks t ON t.version_id=i.version_id AND t.ordinal=1 CROSS JOIN users
            ON CONFLICT DO NOTHING;
    """)
    found = get(prefix + "/search?q=主题")
    assert found["tags"] == [dict(name="主题标签", numItems=1)]
    assert found["genres"] == [dict(name="主题类别", numItems=1)]
    book = get(prefix + "/search?q=0000009")["book"][0]["libraryItem"]
    assert book["addedAt"] == 1420070400000 and book["updatedAt"] > book["addedAt"]
    assert book["media"]["metadata"]["description"] == "A &amp; B &lt;C&gt;"
    # Apply the result limit separately per kind. Counts and edition dates
    # include only visible members of the selected library, even for shared names.
    found = get(prefix + "/search?q=1&limit=3")
    for kind in ("authors", "narrators", "series"):
        expected = sql(f"""SELECT e.name,count(*) FROM named_entities e
                           JOIN item_entities a USING(entity_id) JOIN catalog_items i USING(item_id)
                           WHERE e.kind='{kind}' AND e.name LIKE '%1%' AND i.library_id='{library}'
                             AND NOT i.hidden
                           GROUP BY e.entity_id ORDER BY e.name,e.entity_id LIMIT 3""")
        grouped = [tuple(row.split("|")) for row in expected.splitlines()]
        if kind == "series":
            assert [r["series"]["name"] for r in found[kind]] == [name for name, _ in grouped]
        else:
            assert [(r["name"], str(r["numBooks"])) for r in found[kind]] == grouped
    for term, kind in (("作家9", "authors"), ("丛书0", "series")):
        result = get(prefix + "/search?" + urlencode(dict(q=term, limit=1)))[kind][0]
        entry = result["series"] if kind == "series" else result
        assert entry["name"] == term and entry["addedAt"] == 1420070400000
        assert entry["updatedAt"] >= book["updatedAt"]
    # Omitting limit is a supported unpaginated ABS query.
    author = sql("SELECT entity_id FROM named_entities WHERE name='作家3'")
    query = urlencode(dict(filter="authors." + base64.b64encode(author.encode()).decode()))
    unpaged = get(prefix + "/items?" + query)
    window = get(prefix + "/items?" + query + "&limit=100")
    assert unpaged["total"] == window["total"] > 0
    assert unpaged["results"][:100] == window["results"]
    completed = sql("SELECT md5('item3')::uuid")
    history = get("me/progress")["mediaProgress"]
    record = get("me/progress/" + completed)
    assert record["isFinished"] and record["progress"] == 1 and record in history
    expected = [entry["libraryItemId"] for entry in history
                if not entry["isFinished"] and entry["currentTime"] > 0][:19]
    current = get("me/items-in-progress?limit=19")["libraryItems"]
    assert len(current) > 8 and [book["id"] for book in current] == expected
    assert all(len(entry["media"]["audioFiles"]) == tracks and "progressLastUpdate" in entry
               for entry in current)
    sql("UPDATE library_grants SET can_play=false")
    assert get("me/items-in-progress")["libraryItems"] == []
    assert get("me/progress")["mediaProgress"] == history
    print("ABS track counts, metadata, edition dates, completion-only history and ordered progress batches passed")


def exercise_edits(client, sql, token, password):
    second = client.login("second", password)
    library = sql("SELECT md5('library0')::uuid")
    ids = [sql(f"SELECT md5('item{n}')::uuid") for n in (3, 6)]
    for uid in ids:
        client.request(f"/api/v1/items/{uid}/metadata", second, method="PATCH", status=404,
                       body={"expected_revision": 1, "fields": {"title": "not allowed"}})
    sql(f"INSERT INTO library_grants(library_id,user_id,can_read,can_manage) "
        f"SELECT '{library}',user_id,true,true FROM users WHERE username='second'")
    barrier = threading.Barrier(2)

    def edit(i):
        writer = Client(client.port)
        # Reverse the order of the same, previously absent names. Same name in
        # two roles must produce different entities. All three lists are full.
        names = [f"测试{index}" for index in range(64)]
        if i:
            names.reverse()
        body = dict(expected_revision=1, fields=dict(author_names=names, narrator_names=names,
                                                      series_names=names, title="Café.Value"))
        try:
            barrier.wait(timeout=10)
            return writer.request(f"/api/v1/items/{ids[i]}/metadata", [token, second][i],
                                  method="PATCH", body=body)
        finally:
            writer.http.close()

    with ThreadPoolExecutor(max_workers=2) as pool:
        a, b = pool.map(edit, range(2))
    for role in ("authors", "narrators", "series"):
        assert len(a[role]) == 64 and a[role] == b[role]
    assert len({r["id"] for role in ("authors", "narrators", "series") for r in a[role]}) == 192
    assert sql("SELECT count(*) FROM named_entities WHERE name LIKE '测试%'") == "192"
    assert a["revision"] == b["revision"] == 2

    def patch(expected, fields, status=200, **kwargs):
        return client.request(f"/api/v1/items/{ids[0]}/metadata", token, method="PATCH",
                              body=dict(expected_revision=expected, fields=fields), status=status, **kwargs)

    # Roll back the entire edit, even if a valid sibling was updated first.
    volumes = {r["id"]: i + 1 if i % 2 else None for i, r in enumerate(a["series"])}
    bad = dict(volumes)
    del bad[a["series"][0]["id"]]
    bad[a["authors"][0]["id"]] = 33
    patch(2, dict(series_volumes=bad, title="must roll back"), 422)
    assert client.request("/api/v1/items/" + ids[0], token)["title"] == "Café.Value"
    key = {"Idempotency-Key": str(uuid.uuid4())}
    changed = patch(2, dict(series_volumes=volumes), headers=key)
    assert changed["revision"] == 3
    assert {r["id"]: r["volume"] for r in changed["series"]} == volumes
    assert patch(2, dict(series_volumes=volumes), headers=key) == changed
    assert patch(3, dict(series_volumes=volumes))["revision"] == 3
    assert patch(3, dict(tags=["tag"]))["series"] == changed["series"]
    cleared = patch(4, dict(series_names=[], author_names=[], narrator_names=[]))
    assert cleared["series"] == cleared["authors"] == cleared["narrators"] == []
    assert sql(f"SELECT count(*) FROM item_entities WHERE item_id='{ids[0]}'") == "0"
    print("Concurrent entity creation, volume alignment, atomic rollback, retries and clearing passed")


def benchmark(client, sql, token, abs_token, runs):
    library = sql("SELECT md5('library0')::uuid")
    author = sql("SELECT entity_id FROM named_entities WHERE name='作家3'")
    prefix = "/abs/api/libraries/" + library
    for path in [
        "items?limit=30", "items?cards=true&limit=30&sort=title",
        "items?cards=true&limit=30&library_id=" + library,
        "items?cards=true&author_id=" + author + "&sort=title", "items?cards=true&author_id=" + author,
        "items?q=山海&sort=title&limit=30", "items?q=0000111&sort=relevance&limit=30",
        "items?q=0000111&limit=30", "items?q=山海&sort=relevance&limit=30",
        "items?availability=available&sort=title&limit=30",
        "items?listening=in_progress&sort=title&limit=30",
        "me/continue?limit=30&preview=true", "me/library-home", "discovery/entities?kind=authors",
        "discovery/entities?kind=authors&availability=available",
        prefix + "/items?limit=30", prefix + "/filterdata", prefix + "/search?q=丛书1&limit=10",
        prefix + "/authors?limit=30", prefix + "/series?limit=10", prefix + "/personalized",
    ]:
        abs_mode = path.startswith("/")
        url = path if abs_mode else "/api/v1/" + path
        times = []
        for _ in range(runs + 1):
            start = time.perf_counter()
            client.raw(url, abs_token if abs_mode else token)
            times.append((time.perf_counter() - start) * 1000)
        print(f"median {statistics.median(times[1:]):7.2f} ms  max {max(times[1:]):7.2f} ms  {path}", flush=True)


def concurrent_reads(client, sql, token, abs_token, clients, runs):
    """Mixed requests on independent HTTP connections for one authorized account."""
    library = sql("SELECT md5('library0')::uuid")
    author = sql("SELECT entity_id FROM named_entities WHERE name='作家3'")
    paths = [
        ("/api/v1/items?cards=true&limit=30&sort=title", token),
        ("/api/v1/items?availability=available&sort=title&limit=30", token),
        ("/api/v1/items?author_id=" + author, token),
        ("/api/v1/items?q=0000111&sort=relevance&limit=30", token),
        ("/api/v1/me/library-home", token),
        (f"/abs/api/libraries/{library}/items?limit=30", abs_token),
        (f"/abs/api/libraries/{library}/personalized", abs_token),
        (f"/abs/api/libraries/{library}/search?q=丛书1&limit=10", abs_token),
    ]
    expected = [client.request(*args) for args in paths]
    ready = threading.Barrier(clients)

    def reader(index):
        connection = Client(client.port)
        times = []
        try:
            ready.wait(timeout=10)
            for n in range(runs * len(paths)):
                key = (n + index) % len(paths)
                start = time.perf_counter()
                body, _ = connection.raw(*paths[key])
                times.append(1000 * (time.perf_counter() - start))
                assert json.loads(body) == expected[key], paths[key][0]
            return times
        finally:
            connection.http.close()

    with ThreadPoolExecutor(max_workers=clients) as pool:
        start = time.perf_counter()
        samples = sorted(t for row in pool.map(reader, range(clients)) for t in row)
        elapsed = time.perf_counter() - start
    print(f"{clients} connections, {len(samples)} consistent responses, {len(samples)/elapsed:.1f} req/s, "
          f"p50 {statistics.median(samples):.2f} ms, p95 {samples[(len(samples)*95-1)//100]:.2f} ms", flush=True)


def mixed_snapshots(client, sql, token, abs_token, runs):
    """Measure the same reads while a quarter of the synthetic objects await verification."""
    sql("""UPDATE media_contents SET snapshot_installed=CASE WHEN get_byte(sha256,1)<128 THEN NULL ELSE FALSE END
               WHERE get_byte(sha256,0)<64;
           INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence)
               SELECT version_id,sha256,size_bytes,'MEDIA_GONE','verified_installation'
               FROM media_tracks JOIN media_contents USING(sha256,size_bytes)
               WHERE snapshot_installed IS TRUE AND ordinal=1 LIMIT 150;
           ANALYZE media_contents;
           ANALYZE version_snapshot_faults;""")
    print("Mixed snapshot states, including faults and pending objects", flush=True)
    benchmark(client, sql, token, abs_token, runs)
    # Restore the all-installed fixture expected by the functional tests.
    sql("""DELETE FROM version_snapshot_faults;
           UPDATE media_contents SET snapshot_installed=true WHERE snapshot_installed IS NOT TRUE;
           ANALYZE media_contents;
           ANALYZE version_snapshot_faults;""")


def check(work, env, sql, books=180, tracks=2, runs=0, clients=1, mixed=False):
    password = secrets.token_urlsafe(24)
    run(BIN / "audiobook-api", "bootstrap-user", "trial", env=env, input=password)
    seed(sql, books, tracks)
    with server(work, env) as client:
        token = client.login("trial", password)
        abs_token = client.login("trial", password, abs_client=True)
        if runs:
            benchmark(client, sql, token, abs_token, runs)
        if clients > 1:
            concurrent_reads(client, sql, token, abs_token, clients, runs or 1)
        if mixed:
            mixed_snapshots(client, sql, token, abs_token, runs or 1)
        exercise_pages(client, sql, token, abs_token)
        exercise_snapshots(client, sql, token, abs_token)
        exercise_home(client, sql, token, abs_token)
        exercise_abs(client, sql, abs_token, tracks)
        run(BIN / "audiobook-api", "bootstrap-user", "second", env=env, input=password)
        exercise_edits(client, sql, token, password)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--books", type=int, default=180)
    parser.add_argument("--tracks", type=int, default=2)
    parser.add_argument("--runs", type=int, default=0)
    parser.add_argument("--clients", type=int, default=1, help="also run mixed reads on 2–16 connections")
    parser.add_argument("--mixed", action="store_true", help="repeat measurements with pending and faulted copies")
    args = parser.parse_args()
    if args.books < 180 or args.tracks < 1 or args.runs < 0 or not 1 <= args.clients <= 16:
        parser.error("Use at least 180 books, 1 track, 1–16 clients and a nonnegative run count")
    with tempfile.TemporaryDirectory(prefix="audnext-catalog-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings, **vars(args))
