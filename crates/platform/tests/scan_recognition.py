"""Black-box scanner checks, using a disposable, socket-only PostgreSQL 17 cluster.

Run cargo build --locked then python3 crates/platform/tests/scan_recognition.py.
Set SCAN_LONG_TRACKS=4096 to include the full-length synthetic series.
"""
import base64
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from contextlib import ExitStack

from backend_support import BIN, FFMPEG, FFPROBE, REPO, cluster, process, run

LONG = int(os.environ.get("SCAN_LONG_TRACKS", "0"))


def mp3(path, **tags):
    path.parent.mkdir(parents=True, exist_ok=True)
    metadata = [arg for key, value in tags.items() for arg in ("-metadata", f"{key}={value}")]
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=frequency=330:duration=0.4",
        "-c:a", "libmp3lame", *metadata, path)


def m4b(path, first, last):
    path.parent.mkdir(parents=True, exist_ok=True)
    metadata = (
        ";FFMETADATA1\n"
        f"[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=420\ntitle={first}\n"
        f"[CHAPTER]\nTIMEBASE=1/1000\nSTART=420\nEND=900\ntitle={last}\n"
    )
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=frequency=480:duration=1",
        "-f", "ffmetadata", "-i", "pipe:0", "-map", "0:a", "-map_chapters", "1",
        "-c:a", "aac", "-f", "mp4", path, input=metadata)


def fixture(root, work):
    book = root / "刘慈欣" / "三体{张三}"
    # Only the three tags in a typical Chinese library. No composer or track.
    for n, title in [(10, "宇宙闪烁"), (1, "科学边界"), (2, "台球")]:
        mp3(book / f"{n:04d} {title}.mp3", title=title, artist="刘慈欣", album="三体")
    (book / "desc.txt").write_text("第一段简介\n第二段简介")
    (book.parent / "desc.txt").write_text("作者目录的说明不属于任何一本书")
    mp3(book.parent / "三体{赵六}" / "0001 科学边界.mp3", title="科学边界",
        artist="发行账号", composer="刘慈欣", album="三体")
    for n in (1, 2):
        mp3(root / f"根目录单书{n}.mp3")
        mp3(book.parent / "球状闪电 {李四、王五}" / f"{n:04d} 音频{n}.mp3")
    # A track name must never be treated as the book's author, title or narrator.
    mp3(root / "甲" / "故乡{丙}" / "乙-远方{丁}-0001 开场.mp3")
    # The first track after sorting, not directory order, supplies book tags.
    mp3(root / "乱序" / "01.mp3", track="2/2", album="错书名", artist="次轨作者", title="尾声")
    mp3(root / "乱序" / "02.mp3", track="1/2", album="逆序", artist="首轨作者", title="序章")
    for n, label in ((1, "启程"), (2, "重逢")):
        mp3(root / "原作" / "山海{演员}" / f"{n:04d} {label}.mp3",
            title="统一标题", album="山海", artist="演员", track="1/2")
    discs = root / "作家" / "系列" / "Vol. 2 - 1994 - 童话 - 海岛 {小明} [B0015T963C]"
    for disc in ("CD01", "Disk 2"):
        for n in (2, 1):
            mp3(discs / disc / f"{n}.mp3", title=f"{disc}-{n}", album="童话", track=f"{3-n}/2")
    m4b(root / "内嵌章节" / "01.m4b", "春", "夏")
    m4b(root / "内嵌章节" / "02.m4b", "秋", "冬")
    (root / "重复章表").mkdir()
    for track in (1, 2):
        shutil.copyfile(root / "内嵌章节" / "01.m4b", root / "重复章表" / f"{track}.m4b")
        markers = f"<Markers><Marker><Time>0:00.010</Time><Name>部{track}</Name></Marker></Markers>"
        mp3(root / "分段" / f"{track}.mp3", **{"OverDrive MediaMarkers": markers})
    mp3(root / "主书名 - 副标题" / "01.mp3")
    shutil.copyfile(REPO / "web/public/images/listening-small.webp", root / "主书名 - 副标题" / "cover.webp")
    mp3(root / ".hidden"/"1.mp3")
    mp3(root / "@eaDir"/"1.mp3")
    mp3(root / "忽略"/"1.mp3")
    (root / "忽略"/".ignore").touch()
    mixed = root / "多来源"
    mp3(mixed / "01.mp3", artist="艺人", album_artist="次选", album="音频", title="开始",
        composer="作曲", narrator="标签", genre="小说//文学", date=2025, language="zh",
        grouping="分组 #1a", publisher="书社")
    (mixed / "test.nfo").write_text("Title: NFO\nAuthor: 老张\nRead By: 老李\nTags: 在读, 收藏\n"
                                    "Publisher: 书社\nLanguage: und\nISBN: 123\nUnabridged: yes\nDate: 2025\n")
    (mixed / "desc.txt").write_text("第一行\n第二行")
    (mixed / "reader.txt").write_text("张三,李四\n不采用")
    (mixed / "test.opf").write_text(
        '<package xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata>'
        '<dc:title>OPF</dc:title><dc:creator>作者甲</dc:creator>'
        '<dc:publisher>书社</dc:publisher><dc:language>und</dc:language><dc:date>2025</dc:date>'
        '<dc:subject>OPF分类</dc:subject><dc:subject>文学</dc:subject></metadata></package>')
    (mixed / "metadata.json").write_text(json.dumps({
        "title": "ABS", "series": ["作品集 #3"], "tags": ["在听"],
        "publisher": "书社", "publishedYear": 2025, "publishedDate": "2025-01-01", "language": "und",
        "isbn": "123", "asin": "B0015T963C", "abridged": True,
        "chapters": [{"title": "自定章节", "start": 0, "end": 0.2335}],
    }))
    (mixed / "book.json").write_text('{"metadata":{"title":"原生"}}')
    for color, name in [("red", "red.jpg"), ("green", "green.png")]:
        run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", f"color=c={color}:s=64x64",
            "-frames:v", "1", "-threads", "1", work / name)
    shutil.copyfile(work / "red.jpg", book / "cover.jpg")
    shutil.copyfile(work / "green.png", book / "插图.png")
    shutil.copyfile(work / "green.png", book.parent / "三体{赵六}" / "cover.png")
    for cover in ("附图", "外部"):
        (root / cover).mkdir()
        run(FFMPEG, "-v", "error", "-i", mixed / "01.mp3", "-i", work / "red.jpg",
            "-c", "copy", "-map", "0:a", "-map", "1:v", "-disposition:v", "attached_pic",
            root / cover / "01.mp3")
    shutil.copyfile(work / "green.png", root / "外部" / "Cover.PNG")
    if LONG:
        assert 2 <= LONG <= 10000
        mp3(work / "proto.mp3", title="第99999回", artist="作者甲", album="大书2024")
        audio = (work / "proto.mp3").read_bytes()
        assert b"99999" in audio
        folder = root / "作者甲" / "大书2024{演员}"
        folder.mkdir(parents=True)
        for i in range(LONG, 0, -1):
            path = folder / f"{i:04d} 故事.mp3"
            path.write_bytes(audio.replace(b"99999", f"{i:05d}".encode(), 1))
    return discs.relative_to(root).as_posix(), mixed


def check(work, env, sql):
    root, media, api = work / "library", work / "media", BIN / "audiobook-api"
    for folder in (root, media / "covers", media / "tracks"):
        folder.mkdir(parents=True)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "trial", "--operator", env=env, input=password)
    library = run(api, "add-library", "trial", "测试", root, env=env).splitlines()[-1]
    run(api, "bootstrap-user", "reader", env=env, input=password)
    sql(f"""INSERT INTO library_grants(library_id,user_id,can_read)
        SELECT '{library}',user_id,true FROM users WHERE username='reader'
        ON CONFLICT(library_id,user_id) DO UPDATE SET can_read=true""")
    sql("UPDATE builtin_plugins SET enabled=true WHERE id='audiobookshelf'")
    sql("UPDATE library_roots SET trust_local_moves=true")
    discs, mixed = fixture(root, work)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env.update(AB_PUBLIC_ORIGIN="https://localhost", AB_API_LISTEN=f"127.0.0.1:{port}",
               AB_WORKER_LISTEN="127.0.0.1:0", AB_SCAN_RECONCILE_SECONDS="0", AB_SCAN_STABLE_MS="0",
               AB_MEDIA_DIR=str(media), AB_FFPROBE=FFPROBE, AB_FFMPEG=FFMPEG)
    # Explicitly exercise the optional snapshot journal and repair paths.
    env.update(AB_SCAN_COPY_TRACKS="1")

    def scan(item=None, mode="incremental", expected_error=None, library_id=library):
        target = f"'{uuid.UUID(item)}'" if item else "NULL"
        job = sql(f"INSERT INTO scan_jobs(library_id,mode,target_item_id) "
                  f"VALUES('{library_id}','{mode}',{target}) RETURNING job_id")
        deadline = time.monotonic() + 30 + LONG * 0.25
        while time.monotonic() < deadline:
            row = json.loads(sql("SELECT json_build_object('state',state,'error',error_code,"
                                 "'files',processed,'cache',cache_hits,'probes',probe_calls,'writes',catalog_writes,"
                                 f"'time',ended_at-started_at) FROM scan_jobs WHERE job_id='{job}'"))
            if row["state"] in ("failed", "cancelled", "succeeded"):
                print(mode, row, flush=True)
                assert row["state"] == ("failed" if expected_error else "succeeded"), row
                assert row["error"] == expected_error, row
                assert 0 <= row["cache"] <= row["files"], row
                return row
            time.sleep(0.25 if LONG else 0.08)
        raise TimeoutError(job)

    def request(path, body=None, token=None, method=None):
        headers = {"Content-Type": "application/json", "x-return-tokens": "true", "Idempotency-Key": str(uuid.uuid4())}
        if token:
            headers["Authorization"] = "Bearer " + token
        req = urllib.request.Request(f"http://127.0.0.1:{port}" + path,
            data=json.dumps(body).encode() if body is not None else None, headers=headers, method=method)
        with urllib.request.urlopen(req, timeout=12) as res:
            return json.load(res)

    def locations():
        return json.loads(sql("SELECT json_object_agg(relative_path,item_id) FROM scan_locations WHERE state='available'"))

    with ExitStack() as stack:
        stack.enter_context(process(BIN / "audiobook-worker", env, work / "worker.log"))
        stack.enter_context(process(api, env, work / "api.log"))
        first = scan(mode="full")
        assert first["files"] == 27 + LONG, first
        ids = locations()
        assert len(ids) == 16 + bool(LONG), ids
        creds = dict(username="trial", password=password)
        token = request("/api/v1/auth/login", dict(creds, transport="bearer", device_name="scanner"))["access_token"]
        abs_token = request("/abs/login", dict(creds, username="reader"))["user"]["accessToken"]

        def item(key):
            return request("/api/v1/items/" + ids[key], token=token)

        def assert_search(query, key):
            for suffix in ("", "&sort=title"):
                matches = request("/api/v1/items?q=" + urllib.parse.quote(query) + suffix, token=token)
                assert [v["item_id"] for v in matches["items"]] == [ids[key]], matches

        embedded = item("内嵌章节")["timeline"]
        assert [c["title"] for c in embedded["chapters"]] == ["春", "夏", "秋", "冬"]
        assert embedded["chapters"][2]["start_ms"] == embedded["tracks"][1]["offset_ms"]
        assert embedded["chapters"][3]["start_ms"] == embedded["tracks"][1]["offset_ms"] + 420
        assert [c["title"] for c in item("重复章表")["timeline"]["chapters"]] == ["春", "夏"]
        assert item("主书名 - 副标题")["title"] == "主书名 - 副标题"
        assert item("主书名 - 副标题")["cover"]
        part = item("分段")["timeline"]
        assert [c["title"] for c in part["chapters"]] == ["部1", "部2"]
        assert part["chapters"][0]["end_ms"] == part["tracks"][1]["offset_ms"] + 10
        assert part["chapters"][1]["end_ms"] == part["duration_ms"]
        primary = "刘慈欣/三体{张三}"
        other = "刘慈欣/三体{赵六}"
        untagged = "刘慈欣/球状闪电 {李四、王五}"
        book = item(primary)
        assert book["title"] == "三体" and book["authors"][0]["name"] == "刘慈欣"
        assert book["narrators"][0]["name"] == "张三" and not book["series"]
        assert book["description"] == "第一段简介\n第二段简介" and book["cover"]
        assert book["metadata_sources"] == {"authors": "directory", "title": "audio_tag",
                                           "narrators": "directory", "description": "desc_txt"}
        expected = ["科学边界", "台球", "宇宙闪烁"]
        assert [c["title"] for c in book["timeline"]["chapters"]] == expected
        assert [t["label"] for t in book["timeline"]["tracks"]] == expected
        media_book = request("/abs/api/items/" + ids[primary] + "?expanded=1", token=abs_token)["media"]
        meta = media_book["metadata"]
        assert meta["title"] == "三体" and meta["authors"][0]["name"] == "刘慈欣"
        assert meta["narrators"] == ["张三"] and meta["description"] == book["description"]
        assert media_book["coverPath"] and [c["title"] for c in media_book["chapters"]] == expected
        other_edition = item(other)
        assert ids[primary] != ids[other] and other_edition["title"] == book["title"]
        assert other_edition["authors"] == book["authors"]
        assert other_edition["narrators"][0]["name"] == "赵六" and not other_edition["description"]
        assert len(other_edition["timeline"]["tracks"]) == 1
        bare = item(untagged)
        assert bare["title"] == "球状闪电" and bare["authors"][0]["name"] == "刘慈欣"
        assert [p["name"] for p in bare["narrators"]] == ["李四", "王五"]
        assert not bare["description"] and not bare["cover"]
        assert [c["title"] for c in bare["timeline"]["chapters"]] == ["0001 音频1", "0002 音频2"]
        for field in ("title", "authors", "narrators"):
            assert bare["metadata_sources"][field] == "directory"
        single = item("甲/故乡{丙}")
        assert single["title"] == "故乡" and single["authors"][0]["name"] == "甲"
        assert single["narrators"][0]["name"] == "丙"
        assert item("根目录单书1.mp3")["metadata_sources"]["title"] == "filename"
        reverse = item("乱序")
        assert reverse["title"] == "逆序" and reverse["authors"][0]["name"] == "首轨作者"
        assert [c["title"] for c in reverse["timeline"]["chapters"]] == ["序章", "尾声"]
        repeated = item("原作/山海{演员}")
        assert repeated["title"] == "山海" and repeated["authors"][0]["name"] == "原作"
        assert repeated["narrators"][0]["name"] == "演员"
        assert repeated["metadata_sources"] == {"title": "audio_tag", "authors": "directory",
                                                "narrators": "directory"}
        assert_search("原作", "原作/山海{演员}")
        credits = request("/abs/api/items/" + repeated["item_id"], token=abs_token)["media"]["metadata"]
        assert [a["name"] for a in credits["authors"]] == ["原作"] and credits["narrators"] == ["演员"]
        for kind, expected in [("authors", []), ("narrators", ["演员"])]:
            query = urllib.parse.urlencode(dict(kind=kind, q="演员"))
            matches = request("/api/v1/discovery/entities?" + query, token=token)
            assert [e["name"] for e in matches["items"]] == expected
        assert [c["title"] for c in repeated["timeline"]["chapters"]] == ["0001 启程", "0002 重逢"]
        cd = item(discs)
        assert [c["title"] for c in cd["timeline"]["chapters"]] == ["CD01-2", "CD01-1", "Disk 2-2", "Disk 2-1"]
        assert cd["series"][0]["volume"] == 2 and not cd["bibliography"]
        # No source, including an audio stream with language=und, should contribute publication data.
        assert not sql("""SELECT 1 FROM catalog_items WHERE metadata->'bibliography' ?|
            ARRAY['language','publisher','isbn','asin','publishedYear','publishedDate','abridged']
            OR metadata->'sources' ?| ARRAY['language','publisher','isbn','asin','published_year','published_date','abridged']""")
        assert item("附图")["authors"][0]["name"] == "艺人" and item("附图")["narrators"][0]["name"] == "作曲"
        assert item("附图")["tags"] == ["小说", "文学"]
        assert item("附图")["metadata_sources"]["tags"] == "audio_tag"
        for key, name in ((primary, "red.jpg"), (other, "green.png"), ("附图", "red.jpg"), ("外部", "green.png")):
            digest = sql(f"SELECT encode(sha256,'hex') FROM catalog_items JOIN media_covers USING(cover_id) WHERE item_id='{ids[key]}'")
            assert digest == hashlib.sha256((work / name).read_bytes()).hexdigest()
        if LONG:
            long = item("作者甲/大书2024{演员}")["timeline"]
            assert len(long["tracks"]) == len(long["chapters"]) == LONG
            for i, (track, chapter) in enumerate(zip(long["tracks"], long["chapters"]), 1):
                assert chapter["title"] == track["label"] == f"第{i:05d}回"
                assert track["offset_ms"] == chapter["start_ms"]
                assert chapter["end_ms"] == track["offset_ms"] + track["duration_ms"]
            assert long["duration_ms"] == long["chapters"][-1]["end_ms"]
            expanded = request("/abs/api/items/" + ids["作者甲/大书2024{演员}"] + "?expanded=1", token=abs_token)["media"]
            assert len(expanded["tracks"]) == len(expanded["audioFiles"]) == LONG
            assert expanded["tracks"] == expanded["audioFiles"]
            assert len(expanded["chapters"]) == LONG
            assert expanded["tracks"][-1]["title"] == f"第{LONG:05d}回"
            del long, expanded
        warm = scan()
        assert warm["probes"] == warm["writes"] == 0 and warm["cache"] == warm["files"]
        assert (work / "worker.log").read_text().count("scan_cover_started") == 1
        # A warm multi-track book can contain an intact cache hit, a missing
        # file, and a known fault of the right size. Repair only the latter two.
        def snapshots():
            return json.loads(sql(f"""
                SELECT json_agg(json_build_array(encode(t.sha256,'hex'),t.size_bytes,c.snapshot_cache_key)
                                 ORDER BY t.ordinal)
                FROM media_tracks t JOIN media_contents c USING(sha256,size_bytes)
                WHERE t.version_id='{book["media_version_id"]}'"""))

        before = snapshots()
        folder = media / "tracks"
        def object_path(row):
            return folder / f"{row[0]}-{row[1]}"

        def usage():
            quota = json.loads((folder / ".quota.json").read_text())
            return quota["bytes"], quota["objects"]

        original_usage = usage()
        object_path(before[1]).unlink()
        corrupt = object_path(before[2])
        corrupt.unlink()
        corrupt.write_bytes(bytes(before[2][1]))
        sql(f"""INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence)
                SELECT version_id,sha256,size_bytes,'MEDIA_GONE','verified_installation'
                FROM media_tracks WHERE version_id='{book["media_version_id"]}' AND ordinal=3""")
        assert item(primary)["status_reason"] == "playback_unavailable"
        restored = scan()
        assert restored["files"] == restored["cache"] and not restored["probes"]
        after = snapshots()
        assert before[0] == after[0] and usage() == original_usage
        for index in (1, 2):
            assert before[index][2] != after[index][2]
            assert hashlib.sha256(object_path(after[index]).read_bytes()).hexdigest() == after[index][0]
        assert item(primary) == book
        # A targeted retry always checks bytes, including an unreported fault.
        damaged = object_path(after[0])
        damaged.unlink()
        damaged.write_bytes(bytes(after[0][1]))
        assert scan(ids[primary])["probes"] == 0
        assert hashlib.sha256(damaged.read_bytes()).hexdigest() == after[0][0]
        assert snapshots()[0][2] != after[0][2] and usage() == original_usage
        assert scan(ids[discs])["files"] == 4 and item(discs) == cd
        (root / primary / "desc.txt").write_text("更新书籍简介")
        changed = scan(ids[primary])
        assert changed["files"] == changed["cache"] == 3 and not changed["probes"]
        assert item(primary)["description"] == "更新书籍简介"
        assert item(primary)["timeline"] == book["timeline"] and item(other) == other_edition
        path = "/abs/api/libraries/" + library
        abs_item = request("/abs/api/items/" + ids[discs] + "?expanded=1", token=abs_token)
        assert abs_item["media"]["metadata"]["series"][0]["sequence"] == "2"
        assert abs_item["media"]["numChapters"] == 4
        assert abs_item["media"]["tracks"] == abs_item["media"]["audioFiles"]
        plain = request("/abs/api/items/" + ids[discs], token=abs_token)["media"]
        assert "tracks" not in plain and len(plain["audioFiles"]) == 4
        sql(f"""UPDATE library_grants SET can_play=false WHERE library_id='{library}'
            AND user_id=(SELECT user_id FROM users WHERE username='reader')""")
        limited = request("/abs/api/items/" + ids[discs] + "?expanded=1", token=abs_token)["media"]
        assert limited["tracks"] == [] and limited["audioFiles"] == plain["audioFiles"]
        sql(f"""UPDATE library_grants SET can_play=true WHERE library_id='{library}'
            AND user_id=(SELECT user_id FROM users WHERE username='reader')""")
        # Legacy rows must stop exposing these values immediately, even before a new scan.
        sql(f"""UPDATE catalog_items SET metadata=metadata || jsonb_build_object(
            'bibliography',jsonb_build_object('language','und','publisher','书社','publishedYear','1994',
                'publishedDate','1994-03-01','isbn','123','asin','B0015T963C','abridged',true),
            'sources',metadata->'sources' || jsonb_build_object('language','audio_tag','published_year','directory'))
            WHERE item_id='{ids[discs]}'""")
        assert item(discs) == cd
        managed = request("/api/v1/operations/items/" + ids[discs], token=token)
        assert not {"language", "published_year"}.intersection(managed["base_sources"])
        legacy = request("/abs/api/items/" + ids[discs], token=abs_token)["media"]["metadata"]
        assert not {"publisher", "language", "isbn", "asin", "publishedYear", "publishedDate", "abridged"}.intersection(legacy)
        filters = request(path + "/filterdata", token=abs_token)
        assert "小说" in filters["genres"]
        assert not filters["languages"] and not filters["publishers"] and not filters["publishedDecades"]
        for group, value in [("languages", "und"), ("publishers", "书社"), ("publishedDecades", "1990"),
                             ("missing", "language")]:
            encoded = urllib.parse.quote(base64.b64encode(value.encode()).decode(), safe="")
            assert not request(path + "/items?filter=" + group + "." + encoded, token=abs_token)["total"]
        encoded = urllib.parse.quote(base64.b64encode("文学".encode()).decode(), safe="")
        listing = request(path + "/items?sort=media.metadata.publishedYear&filter=genres." + encoded, token=abs_token)
        assert listing["total"] == 3, listing
        assert request(path + "/search?q=" + urllib.parse.quote("文学"), token=abs_token)["genres"]
        assert request(path + "/series?limit=5", token=abs_token)["results"]
        data = item("多来源")
        assert data["title"] == "原生" and data["authors"][0]["name"] == "作者甲"
        assert data["tags"] == ["在听"] and data["bibliography"]["genres"] == ["OPF分类", "文学"]
        assert data["description"] == "第一行\n第二行" and len(data["narrators"]) == 2
        assert data["timeline"]["chapters"][0]["end_ms"] == 234
        endpoint = "/api/v1/items/" + ids["多来源"] + "/metadata"
        vol = data["series"][0]["id"]
        request(endpoint, {"expected_revision": data["revision"], "fields": {
            "title": "锁定", "series_volumes": {vol: 33}}}, token, "PATCH")
        (mixed / "book.json").unlink()
        (mixed / "metadata.json").write_text('{"title":"新版","series":["作品集 #4"]}')
        scan(ids["多来源"])
        data = item("多来源")
        assert data["title"] == "锁定" and data["series"][0]["volume"] == 33
        request(endpoint, {"expected_revision": data["revision"], "clear_overrides": ["title"], "fields": {}}, token, "PATCH")
        assert item("多来源")["title"] == "新版"
        request(endpoint, {"expected_revision": item("多来源")["revision"], "fields": {
            "series_volumes": {vol: None}}}, token, "PATCH")
        (mixed / "metadata.json").write_text('{"title":"新版","series":["作品集 #5"]}')
        scan(ids["多来源"])
        assert item("多来源")["series"][0]["volume"] is None
        assert item("多来源")["series"][0]["sequence"] is None
        policy_url = "/api/v1/operations/libraries/" + library + "/review"
        default_policy = request("/api/v1/operations/libraries", token=token)[0]
        order = default_policy["metadata_precedence"]
        assert order == ["folderStructure", "audioMetatags", "nfoFile", "txtFiles", "opfFile", "absMetadata"]
        assert "parse_subtitle" not in default_policy
        rules_url = "/api/v1/admin/rules"
        initial_rules = request(rules_url, token=token)
        assert initial_rules["scanner_parse_subtitle"] is False
        assert "scanner_parse_subtitle" not in request("/api/v1/site")
        reader = request("/api/v1/auth/login", dict(creds, username="reader", transport="bearer",
                                                    device_name="reader"))["access_token"]
        try:
            request(rules_url, dict(initial_rules, scanner_parse_subtitle=True), reader, "PUT")
        except urllib.error.HTTPError as error:
            assert error.code == 403
        else:
            raise AssertionError("reader changed a site rule")
        policy = {"review_new_items": False, "metadata_precedence": order[::-1]}
        for arr in [order[:-1], ["folderStructure"] * 6, ["unknown"] + order[1:]]:
            try:
                request(policy_url, dict(policy, metadata_precedence=arr), token, "PUT")
            except urllib.error.HTTPError as error:
                assert error.code == 422
            else:
                raise AssertionError("invalid precedence accepted")
        assert request(policy_url, policy, token, "PUT")["metadata_precedence"] == order[::-1]
        assert request(policy_url, {"review_new_items": False}, token, "PUT")["metadata_precedence"] == order[::-1]
        assert request(rules_url, token=token) == initial_rules
        enabled = request(rules_url, dict(initial_rules, scanner_parse_subtitle=True), token, "PUT")
        assert enabled["scanner_parse_subtitle"] and enabled["version"] == initial_rules["version"] + 1
        # Older admin clients omitting the new setting must preserve it.
        legacy = dict(enabled)
        legacy.pop("scanner_parse_subtitle")
        enabled = request(rules_url, legacy, token, "PUT")
        assert enabled["scanner_parse_subtitle"]
        secondary_root = work / "secondary"
        secondary_key = "作者乙/主标题 - 番外{小林}"
        mp3(secondary_root / secondary_key / "0001 开场.mp3")
        # ABS uses Title when Album is missing. Folder precedence can
        # override this without disturbing the individual chapter titles.
        title_only = "作者乙/漫游{小林}"
        mp3(secondary_root / title_only / "0001 启程.mp3", title="启程")
        mp3(secondary_root / title_only / "0002 返回.mp3", title="返回")
        (secondary_root / ".audiobook-root").write_text(str(uuid.uuid4()))
        secondary = run(api, "add-library", "trial", "第二座书库", secondary_root, env=env).splitlines()[-1]
        scan(mode="full", library_id=secondary)
        ids.update(locations())
        first_title = item(title_only)
        assert first_title["title"] == "启程" and first_title["metadata_sources"]["title"] == "audio_tag"
        second = item(secondary_key)
        assert second["title"] == "主标题" and second["bibliography"]["subtitle"] == "番外"
        assert second["narrators"][0]["name"] == "小林"
        assert item("主书名 - 副标题")["title"] == "主书名 - 副标题"  # not yet rescanned
        policies = {p["library_id"]:p for p in request("/api/v1/operations/libraries", token=token)}
        assert policies[secondary]["metadata_precedence"] == order
        assert policies[library]["metadata_precedence"] == order[::-1]
        request("/api/v1/operations/libraries/" + secondary + "/review",
                dict(policy, metadata_precedence=[order[1], order[0], *order[2:]]), token, "PUT")
        assert scan(ids[title_only], library_id=secondary)["probes"] == 0
        folder_first = item(title_only)
        assert folder_first["title"] == "漫游" and folder_first["metadata_sources"]["title"] == "directory"
        assert folder_first["timeline"] == first_title["timeline"]
        assert [c["title"] for c in folder_first["timeline"]["chapters"]] == ["启程", "返回"]
        # The book title used to decide whether chapter labels are unique
        # is the title known *at* the audio tag step in ABS.
        (secondary_root / title_only / "book.nfo").write_text("Title: 启程")
        secondary_policy = "/api/v1/operations/libraries/" + secondary + "/review"
        request(secondary_policy, dict(policy, metadata_precedence=[order[0], order[2], order[1], *order[3:]]),
                token, "PUT")
        scan(ids[title_only], library_id=secondary)
        fallback = item(title_only)["timeline"]
        assert [c["title"] for c in fallback["chapters"]] == ["0001 启程", "0002 返回"]
        request(secondary_policy, dict(policy, metadata_precedence=order), token, "PUT")
        scan(ids[title_only], library_id=secondary)
        assert item(title_only)["timeline"] == first_title["timeline"]
        scan(ids["原作/山海{演员}"])
        assert item("原作/山海{演员}")["authors"][0]["name"] == "原作"
        assert item("原作/山海{演员}")["timeline"] == repeated["timeline"]
        scan(ids["多来源"])
        assert item("多来源")["title"] == "多来源"
        scan(ids[discs])
        assert item(discs)["bibliography"]["subtitle"] == "海岛"
        scan(ids["主书名 - 副标题"])
        assert item("主书名 - 副标题")["title"] == "主书名"
        assert_search("副标题", "主书名 - 副标题")
        request(policy_url, dict(policy, metadata_precedence=order), token, "PUT")
        disabled = request(rules_url, dict(enabled, scanner_parse_subtitle=False), token, "PUT")
        assert not disabled["scanner_parse_subtitle"]
        scan(ids[secondary_key], library_id=secondary)
        second_again = item(secondary_key)
        assert second_again["title"] == "主标题 - 番外"
        assert "subtitle" not in second_again["bibliography"]
        assert second_again["timeline"] == second["timeline"]
        scan(ids["主书名 - 副标题"])
        assert item("主书名 - 副标题")["title"] == "主书名 - 副标题"
        (mixed / "metadata.json").unlink()
        scan(ids["多来源"])
        opf = item("多来源")
        assert opf["title"] == "OPF" and opf["tags"] == ["在读", "收藏"]
        assert opf["metadata_sources"]["genres"] == "opf" and opf["metadata_sources"]["tags"] == "nfo"
        assert_search("OPF分类", "多来源")
        (mixed / "test.opf").unlink()
        scan(ids["多来源"])
        assert item("多来源")["title"] == "NFO"
        sidecar = root / "内嵌章节" / "metadata.json"
        for content, diagnostic in [
            ("{", "INVALID_SIDECAR"),
            ('{"chapters":[{"title":"错位","start":0,"end":300}]}', "INVALID_SIDECAR_CHAPTERS"),
        ]:
            sidecar.write_text(content)
            scan(ids["内嵌章节"], expected_error=diagnostic)
            assert item("内嵌章节")["timeline"] == embedded
            assert sql(f"SELECT diagnostic FROM scan_locations WHERE item_id='{ids['内嵌章节']}'") == diagnostic
        sidecar.write_text(json.dumps({
            "chapters": [{"title": "高优先级", "start": 0.1, "end": 0.7}],
        }))
        scan(ids["内嵌章节"])
        custom = item("内嵌章节")["timeline"]
        assert [c["title"] for c in custom["chapters"]] == ["高优先级"]
        assert not sql(f"SELECT diagnostic FROM scan_locations WHERE item_id='{ids['内嵌章节']}'")
        (root / "内嵌章节" / "book.json").write_text(json.dumps({
            "chapters": [{"title": "整书", "start_ms": 0, "end_ms": embedded["duration_ms"]}],
        }))
        scan(ids["内嵌章节"])
        assert [c["title"] for c in item("内嵌章节")["timeline"]["chapters"]] == ["整书"]
        (root / "忽略"/".ignore").unlink()
        scan()
        assert "忽略" in locations()
        renamed = "刘慈欣/球状闪电{李四、王五}"
        (root / untagged).rename(root / renamed)
        scan()
        assert ids[untagged] == locations()[renamed]
        # Neither ordering of tagged and untagged tracks should discard
        # embedded chapters or omit navigation for a whole episode.
        for name, position in [("首轨有章", 1), ("尾轨有章", 3)]:
            for number in range(1, 4):
                if number == position:
                    m4b(root / name / f"{number:02}.m4b", "上", "下")
                else:
                    mp3(root / name / f"{number:02}.mp3")
        scan()
        ids.update(locations())
        for name, titles in [("首轨有章", ["上", "下", "02", "03"]),
                             ("尾轨有章", ["01", "02", "上", "下"])]:
            mixed_timeline = item(name)["timeline"]
            assert [c["title"] for c in mixed_timeline["chapters"]] == titles
            starts = {c["start_ms"] for c in mixed_timeline["chapters"]}
            assert all(t["offset_ms"] in starts for t in mixed_timeline["tracks"])
        # A directory identifies each role independently of how Artist is populated.
        multi = "甲、乙/新书 {丙、丁}"
        mp3(root / multi / "01.mp3", album="新书·完整版", artist="丁、丙等")
        mp3(root / "独著/自述{独著}/01.mp3", artist="制作团队")
        mp3(root / "书生/随笔/01.mp3", artist="制作团队", composer="念白")
        mp3(root / "访谈{小林}/01.mp3", artist="小林等")
        mp3(root / "混合/01.mp3", album_artist="笔名、Jo等人")
        (root / "混合/reader.txt").write_text("JO")
        scan()
        ids.update(locations())

        def credits_for(key):
            data = item(key)
            return [{person["name"] for person in data[role]} for role in ("authors", "narrators")]

        assert credits_for(multi) == [{"甲", "乙"}, {"丙", "丁"}]
        assert item(multi)["title"] == "新书·完整版"
        assert credits_for("独著/自述{独著}") == [{"独著"}, {"独著"}]
        assert credits_for("书生/随笔") == [{"书生"}, {"念白"}]
        assert credits_for("访谈{小林}") == [set(), {"小林"}]
        assert credits_for("混合") == [{"笔名"}, {"JO"}]
        # Changes to the credits only require the original cached probe.
        original = item(multi)
        endpoint = "/api/v1/items/" + ids[multi] + "/metadata"
        request(endpoint, {"expected_revision": original["revision"], "fields": {
            "author_names": ["手动作者"], "narrator_names": ["手动演播"]}}, token, "PATCH")
        (root / multi / "book.json").write_text('{"metadata":{"authors":["另署名"],"narrators":["另演播"]}}')
        assert scan(ids[multi])["probes"] == 0
        assert credits_for(multi) == [{"手动作者"}, {"手动演播"}]
        request(endpoint, {"expected_revision": item(multi)["revision"], "fields": {},
                           "clear_overrides": ["authors", "narrators"]}, token, "PATCH")
        assert credits_for(multi) == [{"另署名"}, {"另演播"}]
        (root / multi / "book.json").unlink()
        assert scan(ids[multi])["probes"] == 0
        assert credits_for(multi) == [{"甲", "乙"}, {"丙", "丁"}]
        assert item(multi)["timeline"] == original["timeline"]
        assert scan()["writes"] == 0
        print("Scanner, metadata, native and ABS API checks passed", flush=True)


if __name__ == "__main__":
    if not FFMPEG or not FFPROBE:
        raise SystemExit("Set AB_FFMPEG and AB_FFPROBE or add both tools to PATH")
    with tempfile.TemporaryDirectory(prefix="audnext-scan-") as directory:
        with cluster(Path(directory)) as settings:
            check(Path(directory), *settings)
