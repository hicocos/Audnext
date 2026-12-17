"""Reader-only ABS HTTP contracts on an isolated upgrade from 0060."""
from datetime import datetime, timezone
from pathlib import Path
import base64
from urllib.parse import urlencode
import secrets
import tempfile
import uuid

from abs_reader import fixture
from abs_routes import check_routes
from thumbnails import image
from backend_support import cluster, server


def check(work, env, sql):
    password = fixture(work, env, sql)
    library, alt, denied = [sql(f"SELECT md5('library{n}')::uuid") for n in range(3)]
    item, six, nine, inaccessible, outside, hidden = [
        sql(f"SELECT md5('item{n}')::uuid") for n in (3,6,9,2,1,100)]
    series = sql("SELECT entity_id FROM named_entities WHERE name='丛书0'")
    actor = sql("SELECT user_id FROM users WHERE username='trial'")
    sql(f"""
        INSERT INTO media_chapters(version_id,title,start_ms,end_ms)
            VALUES(md5('version3')::uuid,'第一章',0,11000);
        UPDATE catalog_items SET metadata=metadata || '{{"bibliography":{{"genres":["悬疑"]}}}}'
            WHERE item_id='{item}';
        UPDATE catalog_items SET overrides=overrides || '{{"tags":["ASIN:B012345678"]}}' WHERE item_id='{item}';
    """)
    with server(work, env) as c:
        check_routes(c)
        native = c.login("trial", password)
        def login(name):
            return c.request("/abs/login", body=dict(username=name,password=password),
                             headers={"x-return-tokens":"true"})["user"]
        signed = login("trial")
        token = signed["accessToken"]
        second = login("another")
        other = second["accessToken"]
        def req(path, auth=None, **kw):
            return c.request("/abs/api/"+path, auth or token, **kw)

        assert c.raw("/abs/healthcheck")[0] == b"OK"
        assert c.request("/abs/status")["serverVersion"] == "2.39.0"
        assert signed["type"]=="user" and not signed["permissions"]["update"]
        base = f"libraries/{library}"
        for path in (base+"/stats", base+"/collections", "collections", "me/sessions", "me/listening-stats",
                     "me/listening-sessions","me/stats/year/2024","search/providers"):
            c.raw("/abs/api/"+path,status=401)
            c.raw("/abs/api/"+path,native,status=401)
        for path in ("sessions","sessions/open","users","users/"+actor,"backups","stats/server",
                     "filesystem","tasks","tags","genres","feeds",f"items/{item}/metadata-object"):
            c.raw("/abs/api/"+path,token,status=404)
        digest=image(work/"img.jpg","blue","100x100")
        cover=work/"media"/"covers"/(digest+".jpg")
        (work/"img.jpg").rename(cover)
        sql(f"""WITH inserted AS (INSERT INTO media_covers(version_id,sha256,size_bytes,extension)
              VALUES(md5('version9')::uuid,decode('{digest}','hex'),{cover.stat().st_size},'jpg') RETURNING cover_id)
              UPDATE catalog_items SET cover_id=inserted.cover_id FROM inserted WHERE item_id='{nine}'""")
        cover_url=f"/api/items/{nine}/cover"
        assert c.raw("/abs"+cover_url,token)[1]["x-accel-redirect"].startswith("/_internal_media/covers/")
        assert req("search/covers?title=0000009")["results"]==[cover_url]
        assert req(base+"/filterdata")["bookCount"]==35
        assert len(req(base+"/narrators")["narrators"])==35
        assert req(base+"/series/"+series)["id"]==series
        assert "progress" in req("series/"+series+"?include=progress")
        stats = req(base+"/stats")
        assert stats["totalItems"] == 35 and stats["totalDuration"] == 35*180
        assert stats["totalSize"] == 35*900 and stats["numAudioTracks"] == 35*3
        assert len(stats["longestItems"]) == len(stats["largestItems"]) == 10
        assert stats["authorsWithCount"][0]["name"] == "作家3" and stats["totalGenres"] == 1
        req(f"libraries/{denied}/stats",status=404)
        def batch(ids, status=200):
            return req("items/batch/get", body=dict(libraryItemIds=ids),status=status)
        books = batch([six,item,six])["libraryItems"]
        assert [b["id"] for b in books] == [six,item] and len(books[0]["media"]["audioFiles"])==3
        batch([hidden],404)
        batch([item,inaccessible],404)
        batch([],400)
        assert req("search/providers")["providers"]["books"][0]["value"]=="audnext"
        book, = req("search/books?title=0000003&author=作家3")
        assert book["id"] == item
        assert req("search/books?title=0000002") == []
        assert req("search/covers?title=0000003") == {"results":[]}
        assert req("search/authors?q=作家3")["name"] == "作家3"
        assert req("search/authors?q=作家98") is None
        assert req("search/chapters?asin=B012345678") == {"chapters":[dict(title="第一章",start=0,end=11)]}
        assert "error" in req("search/chapters?asin=invalid")
        assert "error" in req("search/chapters?id="+inaccessible)
        print("Library statistics, batch item details and catalog-scoped metadata passed")
        collapsed=base+"/items?collapseseries=1"
        full=req(collapsed)
        assert full["collapseseries"] and full["total"]==len(full["results"])==9
        grouped=[book["collapsedSeries"] for book in full["results"] if "collapsedSeries" in book]
        assert sum(g["numBooks"] for g in grouped)==35
        assert next(g for g in grouped if g["id"]==series)["libraryItemIds"]==[nine,six,item]
        assert full["results"]==sum((req(collapsed+f"&page={n}&limit=3")["results"] for n in range(3)),[])
        def filtered(route,group,value):
            encoded=base64.b64encode(value.encode()).decode()
            return req(base+route+"?"+urlencode(dict(filter=group+"."+encoded)))
        by_genre=filtered("/series","genres","悬疑")
        assert by_genre["total"]==1 and by_genre["results"][0]["id"]==series
        assert len(by_genre["results"][0]["books"])==3
        assert filtered("/items","series",series)["results"][0]["media"]["metadata"]["series"]["id"]==series
        assert req(base+"/items?filter=recent")["total"]==35
        assert "newest-authors" in {s["id"] for s in req(base+"/personalized")}
        print("Series collapse, filtering, personalized shelves and stable pagination passed")

        assert req("collections") == {"collections":[]}
        saved = req("playlists",body=dict(libraryId=library,name="读者的书单",
                    items=[dict(libraryItemId=id) for id in (six,item)]))
        collection, = req("collections")["collections"]
        assert [b["id"] for b in collection["books"]] == [six,item]
        path = "collections/"+saved["id"]
        assert req(path) == collection
        req(path,other,status=404)
        req(path,method="DELETE",status=404)
        req("collections",body={},status=404)
        assert req(base+"/collections?limit=1&page=0")["results"] == [collection]
        assert req(base+"/collections?limit=1&page=1")["results"] == []
        assert req(f"libraries/{alt}/collections")["total"] == 0
        req(f"libraries/{denied}/collections",status=404)
        copy = "playlists/collection/"+saved["id"]
        req(copy,other,method="POST",status=404)
        cloned = req(copy,method="POST")
        assert cloned["id"] != saved["id"] and cloned["items"] == saved["items"]
        assert req(base+"/collections")["total"] == 2 and req("collections",other)=={"collections":[]}
        print("Personal collections, paging, copies and read-only boundaries passed")

        timestamp = int(datetime(2024,7,20,2,0,0,tzinfo=timezone.utc).timestamp()*1000)
        row = dict(libraryItemId=item,userId=second["id"],mediaType="book",episodeId=None,
                   id=str(uuid.uuid4()),startedAt=timestamp-25000,updatedAt=timestamp,
                   timeListening=20.5,startTime=1,currentTime=21.5,displayTitle="伪造",
                   deviceInfo=dict(clientName="test"))
        local = "session/local"
        def sync(*rows, status=200):
            return req(local+"-all",body=dict(sessions=list(rows)),status=status)
        position = "me/progress/"+item
        for invalid in (dict(row,id=""),dict(row,mediaType="podcast"),dict(row,episodeId="podcast"),dict(row,timeListening=-1),
                        dict(row,startedAt=timestamp+1),dict(row,currentTime=181.001),dict(row,updatedAt=2**50)):
            req(local,body=invalid,status=422)
        req(local,body=dict(row,libraryItemId=inaccessible),status=404)
        assert req(local,body=row) is None
        assert req(position)["currentTime"]==21.5 and req(position)["lastUpdate"]==timestamp
        assert req(position)["startedAt"]==row["startedAt"]
        req(position,other,status=404)
        newer = dict(row,updatedAt=timestamp+10000,currentTime=31.5,timeListening=30.5)
        completed = dict(newer,id="local-6",libraryItemId=six,currentTime=180,timeListening=31)
        result = sync(newer, row, {}, dict(row,libraryItemId=inaccessible), completed)["results"]
        assert [(r["success"],r["progressSynced"]) for r in result] == [
            (True,True),(True,False),(False,False),(False,False),(True,True)],result
        assert not sync(dict(newer,libraryItemId=nine))["results"][0]["success"]
        assert not sync(completed)["results"][0]["progressSynced"]
        assert req(position)["currentTime"] == 31.5
        assert req("me/progress/"+six)["finishedAt"] == completed["updatedAt"]
        listens = "me/listening-sessions"
        stats = "me/listening-stats"
        assert req(listens,other)["total"]==0 and req(stats,other)["totalTime"]==0
        for kind in ("listening-sessions","listening-stats"):
            req("users/"+second["id"]+"/"+kind,status=404)
        page = req(listens+"?itemsPerPage=1&page=1")
        assert page["total"]==page["numPages"]==2 and len(page["sessions"])==1 and page["page"]==1
        assert req(listens+"?itemsPerPage=1&page=2")["sessions"]==[]
        detail = "me/item/listening-sessions/"
        entry, = req(detail+item)["sessions"]
        assert entry["id"]==row["id"] and entry["timeListening"]==30.5 and entry["currentTime"]==31.5
        assert entry["displayTitle"]=="山海 0000003 演义" and entry["userId"]==actor
        req(detail+inaccessible,status=404)
        assert req("users/"+actor+"/listening-sessions")["sessions"][0]["user"]["username"]=="trial"
        summary = req(stats)
        assert summary==req("users/"+actor+"/listening-stats")
        assert summary["totalTime"]==61.5 and summary["days"]=={"2024-07-20":61.5}
        assert summary["dayOfWeek"]=={"Saturday":61.5} and summary["items"][item]["timeListening"]==30.5
        assert sql("SELECT count(*) FROM playback_events")=="0"
        year = req("me/stats/year/2024")
        assert year["numBooksListened"]==2 and year["numBooksFinished"]==1
        assert year["longestAudiobookFinished"]["id"]==six and year["totalListeningSessions"]==2
        assert year["topAuthors"][0]["name"]=="作家3" and year["topGenres"][0]["genre"]=="悬疑"
        assert year["mostListenedMonth"]["month"]==6 and year["totalListeningTime"]==62
        assert req("me/stats/year/2020")["numBooksListened"]==0
        req("me/stats/year/wrong",status=400)
        print("Offline sync, retries, per-item history, statistics and yearly recap passed")

        patch = "me/progress/batch/update"
        req(patch,method="PATCH",body=[],status=400)
        sql("UPDATE access_group_limits SET sync_batch=1")
        req(patch,method="PATCH",body=[row,row],status=413)
        sync(row,row,status=413)
        sql("UPDATE access_group_limits SET sync_batch=100")
        updates = [dict(libraryItemId=item,currentTime=60.125), dict(libraryItemId=six,isFinished=False),
                   dict(libraryItemId=hidden,isFinished=True),dict(libraryItemId=nine,progress=0.25)]
        req(patch,method="PATCH",body=updates+[{},dict(libraryItemId='bad')])
        assert req(position)["currentTime"]==60.125
        assert req(position)["startedAt"]==row["startedAt"]
        assert not req("me/progress/"+six)["isFinished"]
        assert req("me/progress/"+nine)["currentTime"]==45
        assert not sync(dict(newer,id="old"))["results"][0]["progressSynced"]
        assert req(position)["currentTime"]==60.125
        assert sql(f"SELECT count(*) FROM user_progress WHERE item_id='{hidden}'")=="0"
        hide = "/remove-from-continue-listening"
        c.raw("/abs/api/"+position+hide,token,method="HEAD")
        assert not req(position)["hideFromContinueListening"]
        assert req(position+hide)["id"]==actor and req(position)["hideFromContinueListening"]
        req(position,method="PATCH",body=dict(hideFromContinueListening=False))
        assert not req(position)["hideFromContinueListening"]
        pref = "me/series/"+series
        assert req(pref+hide)["seriesHideFromContinueListening"]==[series]
        assert req("me",other)["seriesHideFromContinueListening"]==[]
        assert req(pref+"/readd-to-continue-listening")["seriesHideFromContinueListening"]==[]
        req(pref+hide)
        sql(f"UPDATE library_grants SET can_read=false WHERE library_id='{library}' AND user_id='{actor}'")
        assert req(stats)["totalTime"]==0 and req(listens)["total"]==0
        assert req("me/stats/year/2024")["numBooksListened"]==0
        # The same series still has visible entries in another library.
        assert req("me")["seriesHideFromContinueListening"]==[series]
        sql(f"UPDATE library_grants SET can_read=false WHERE library_id='{alt}' AND user_id='{actor}'")
        assert req("me")["seriesHideFromContinueListening"]==[]
        assert req("collections")=={"collections":[]}
        req(path,status=404)
        req(pref+hide,status=404)
        req(position+hide,status=404)
        req(local,body=row,status=404)
        sql(f"UPDATE library_grants SET can_read=true WHERE library_id='{library}' AND user_id='{actor}'")
        print("Batched progress and hidden series, stale updates, account isolation and grant revocation passed")

        devices = "me/sessions"
        extra = login("trial")
        current = req(devices)
        assert current["total"]==2 and sum(r["current"] for r in current["sessions"])==1
        assert req(devices+"?itemsPerPage=1&page=1")["numPages"]==2
        remove = devices+"/"+next(r["id"] for r in current["sessions"] if not r["current"])
        req(remove,other,method="DELETE",status=404)
        req(remove,method="DELETE")
        req("me",extra["accessToken"],status=401)
        req(remove,method="DELETE",status=404)
        assert req(devices)["total"]==1
        family = sql(f"SELECT family_id FROM credential_families JOIN devices USING(device_id) WHERE user_id='{actor}' AND plugin_id IS NULL LIMIT 1")
        req(devices+"/"+family,method="DELETE",status=404)
        assert c.request("/api/v1/me",native)["username"]=="trial"
        new = secrets.token_urlsafe(24)
        def change(old, refresh, status):
            return req("me/password",method="PATCH",headers={"x-refresh-token":refresh},status=status,
                       body=dict(password=old,newPassword=new))
        sql("UPDATE access_group_limits SET device_limit=2")
        change("wrong-password",signed["refreshToken"],422)
        change(password,second["refreshToken"],401)
        issued = change(password,signed["refreshToken"],200)
        assert issued["success"]
        req("me",status=401)
        c.raw("/api/v1/me",native,status=401)
        token = issued["user"]["accessToken"]
        assert req("me")["id"]==actor and req("me",other)["id"]==second["id"]
        assert req(devices)["total"]==1
        c.raw("/abs/auth/refresh",method="POST",headers={"x-refresh-token":signed["refreshToken"]},status=401)
        jwt = c.request("/abs/auth/refresh",method="POST",headers={"x-refresh-token":issued["user"]["refreshToken"]})
        assert jwt["user"]["id"]==actor
        sql("UPDATE access_group_limits SET device_limit=12")
        password = new
        print("ABS device scope, password checks, rotation and revocation passed")
    with server(work,env) as c:
        token = c.login("trial",password,abs_client=True)
        assert req("me")["seriesHideFromContinueListening"]==[series]
        assert req(listens)["total"]==3 and req(position)["currentTime"]==60.125
        req(position,method="DELETE")
        assert not sync(dict(row,id="after-reset",updatedAt=timestamp+35000))["results"][0]["progressSynced"]
        req(position,status=404)
        # Changing a password without a refresh header must still leave a
        # slot available for ABS, which cannot supply a native device ID.
        sql("UPDATE access_group_limits SET device_limit=2")
        next_password=secrets.token_urlsafe(24)
        req("me/password",method="PATCH",body=dict(password=password,newPassword=next_password))
        req("me",status=401)
        token=c.login("trial",next_password,abs_client=True)
        assert req(devices)["total"]==1
        sql("UPDATE builtin_plugins SET enabled=false WHERE id='audiobookshelf'")
        for url in ("/abs/healthcheck","/abs/api/me/listening-stats","/abs/api/collections"):
            c.raw(url,token,status=404)
    sql(f"SELECT erase_reader_account('{actor}')")
    assert sql(f"SELECT count(*) FROM abs_local_sessions WHERE user_id='{actor}'")=="0"
    assert sql(f"SELECT count(*) FROM abs_hidden_series WHERE user_id='{actor}'")=="0"
    print("0060 migration, restart, plugin shutdown and account erasure passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="abs-compat-") as directory:
        work = Path(directory)
        with cluster(work, through=60) as settings:
            check(work, *settings)
