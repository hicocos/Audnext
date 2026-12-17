"""ABS reader operations through the public HTTP interface on a disposable cluster."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import secrets
import tempfile
import uuid

from backend_support import BIN, Client, cluster, grant_roles, run, server
from catalog import seed


def fixture(work, env, sql):
    password = secrets.token_urlsafe(24)
    for name in ("trial", "another"):
        run(BIN / "audiobook-api", "bootstrap-user", name, env=env, input=password)
    seed(sql, 105, 3)
    sql("""
        UPDATE access_group_limits SET device_limit=12;
        INSERT INTO library_grants(library_id,user_id,can_read,can_play)
          SELECT md5('library0')::uuid,user_id,true,true FROM users WHERE username='another'
          ON CONFLICT (library_id,user_id) DO UPDATE SET can_read=true,can_play=true;
        INSERT INTO item_entities(item_id,entity_id)
          SELECT md5('item'||n)::uuid,entity_id FROM named_entities CROSS JOIN unnest(ARRAY[1,2,6,9,100]) n
          WHERE kind='authors' AND name='作家3';
        DELETE FROM item_entities a USING named_entities e
          WHERE a.entity_id=e.entity_id AND e.kind='series' AND a.item_id=md5('item1')::uuid;
        UPDATE item_entities a SET volume=CASE WHEN item_id=md5('item3')::uuid THEN 12
            WHEN item_id=md5('item6')::uuid THEN 3 ELSE 1 END FROM named_entities e
          WHERE e.entity_id=a.entity_id AND e.name='丛书0';
        UPDATE catalog_items SET overrides='{"description":"a & b <c>"}' WHERE item_id=md5('item3')::uuid;
        INSERT INTO entity_avatars(entity_id,jpeg)
            SELECT entity_id,decode('ffd8ff01ffd9','hex') FROM named_entities WHERE name='作家3';
    """)
    # Run the upgrade over real 0059 rows, including a native multi-library list.
    sql("""
        INSERT INTO user_bookmarks(bookmark_id,user_id,item_id,position,note,updated_at)
            SELECT gen_random_uuid(),user_id,i.item_id,jsonb_build_object('media_version_id',i.version_id,
                    'track_id',t.track_id,'track_ms',1000,'book_ms',1000),'旧书签','2024-01-01'
            FROM users CROSS JOIN catalog_items i JOIN media_tracks t USING (version_id)
            WHERE username='trial' AND i.item_id=md5('item3')::uuid AND t.ordinal=1;
        INSERT INTO user_collections(user_id,collection_id,name,item_ids,revision)
            SELECT user_id,gen_random_uuid(),'跨库',ARRAY[md5('item1')::uuid,md5('item3')::uuid],3
            FROM users WHERE username='trial';
    """)
    run(BIN / "audiobook-api", "migrate", env=env)
    grant_roles(sql)
    return password


def check(work, env, sql):
    password = fixture(work, env, sql)
    assert sql("SELECT bool_and(created_at=updated_at) FROM user_bookmarks") == "t"
    library, alt, denied = [sql(f"SELECT md5('library{n}')::uuid") for n in range(3)]
    item, six, nine, inaccessible, outside, hidden = [
        sql(f"SELECT md5('item{n}')::uuid") for n in (3,6,9,2,1,100)]
    author = sql("SELECT entity_id FROM named_entities WHERE name='作家3'")
    narrator = sql("SELECT entity_id FROM named_entities WHERE name='演播3'")
    actor = sql("SELECT user_id FROM users WHERE username='trial'")
    with server(work, env) as c:
        native = c.login("trial", password)
        login = c.request("/abs/login", body=dict(username="trial",password=password),
                          headers={"x-return-tokens":"true"})["user"]
        token = login["accessToken"]
        other = c.login("another",password,abs_client=True)
        def req(path, auth=None, **kw):
            return c.request("/abs/api/" + path, auth or token, **kw)

        details = f"authors/{author}"
        works = details + "?include=items,series"
        base = f"libraries/{library}"
        by_library = base + "/playlists"
        for url in (details,details+"/image", by_library,"playlists","me/bookmarks"):
            c.raw("/abs/api/"+url, status=401)
            c.raw("/abs/api/"+url, native, status=401)
        assert req(details)["id"] == author and "libraryItems" not in req(details)
        assert "series" not in req(details+"?include=items")
        page = req(works)
        assert page["numBooks"] == 4 and page["name"] == "作家3"
        assert {b["id"] for b in page["libraryItems"]} == {item,six,nine,outside}
        assert inaccessible not in str(page) and hidden not in str(page)
        assert len(page["series"]) == 1
        series, = page["series"]
        assert [b["id"] for b in series["items"]] == [nine,six,item]
        assert series["items"][2]["media"]["metadata"]["description"] == "a &amp; b &lt;c&gt;"
        assert series["items"][2]["media"]["metadata"]["series"]["sequence"] == "12"
        assert req(works+"&libraryId="+library)["numBooks"] == 3
        assert req(works,other)["numBooks"] == 3
        assert req(works+"&libraryId="+alt)["series"] == []
        req(works+"&libraryId="+denied,status=404)
        req("authors/"+narrator,status=404)
        req("authors/missing",status=404)
        assert page["imagePath"] == "/api/"+details+"/image"
        jpeg, headers = c.raw("/abs"+page["imagePath"]+"?token="+token)
        assert jpeg == bytes.fromhex("ffd8ff01ffd9") and headers["Content-Type"] == "image/jpeg"
        assert any(a.get("imagePath")==page["imagePath"] for a in req(base+"/authors")["authors"])
        print("Author details, ordered series, visibility, local portrait and credential boundaries passed")

        marks = "me/bookmarks"
        write = f"me/item/{item}/bookmark"
        native_marks = f"/api/v1/items/{item}/bookmarks"
        assert login["bookmarks"] == req(marks)["bookmarks"] == [
            dict(libraryItemId=item, time=1, title="旧书签", createdAt=1704067200000)]
        assert not req(marks,other)["bookmarks"]
        assert not req(marks+"/"+item,other)["bookmarks"]
        req(marks+"/"+inaccessible, status=404)
        req(f"me/item/{hidden}/bookmark", body=dict(time=0,title="不可见"),status=404)
        req(write,body=dict(time=3,title="缺失"),method="PATCH",status=404)
        for time in (-1,180.001,1e99):
            assert req(write,body=dict(time=time,title="越界"),status=422)["code"] == "INVALID_POSITION"
        req(write,body=dict(time=0,title=" "),status=422)
        req(write,body=dict(time=0,title="x"*2049),status=422)
        req(write,body=dict(title="缺少时间"),status=422)
        for seconds in (0,59.999,60,60.125,180):
            data = dict(time=seconds,title="边界")
            mark = req(write,body=data)
            assert mark["libraryItemId"] == item and mark["time"] == seconds and mark["title"] == "边界"
            assert req(write,body=data) == mark
        current = c.request(native_marks,native)["items"]
        assert len(current) == 6
        second = next(m for m in current if m["position"]["book_ms"]==60125)
        assert second["position"]["track_ms"] == 125 and second["revision"] == 1
        old = req(write,body=dict(time="60.125",title="覆盖"))
        edited = req(write,method="PATCH",body=dict(time=60.125,title="改标题"))
        assert edited == dict(old,title="改标题") and edited in req(marks+"/"+item)["bookmarks"]
        assert req("me")["bookmarks"] == req(marks)["bookmarks"]
        assert req("authorize",method="POST")["user"]["bookmarks"] == req(marks)["bookmarks"]
        saved = c.request(native_marks,native)["items"]
        assert saved[0]["note"] == "改标题" and saved[0]["revision"] == 3
        req(write+"/60.125",other,method="DELETE",status=404)
        req(write+"/60.125",method="DELETE")
        req(write+"/60.125",method="DELETE",status=404)
        assert len(c.request(native_marks,native)["items"]) == 5
        req(write+"/NaN",method="DELETE",status=422)
        def add_simultaneously(i):
            client = Client(c.port)
            try:
                return client.request("/abs/api/"+write,token,body=dict(time=10.25,title="重复"))["createdAt"]
            finally:
                client.http.close()
        with ThreadPoolExecutor(max_workers=4) as pool:
            assert len(set(pool.map(add_simultaneously,range(8)))) == 1
        assert len(req(marks)["bookmarks"]) == 6
        assert not req(marks,other)["bookmarks"]
        print("ABS/native bookmarks, login payloads, time bounds, concurrency, retries and isolation passed")

        lists = "playlists"
        named = "/api/v1/me/collections"
        def members(*ids):
            return [dict(libraryItemId=id) for id in ids]
        def order(result):
            for row in result["items"]:
                assert row["libraryItemId"] == row["libraryItem"]["id"]
                assert row["libraryItem"]["libraryId"] == result["libraryId"]
                assert len(row["libraryItem"]["media"]["audioFiles"]) == 3
            return [r["libraryItemId"] for r in result["items"]]
        assert req(lists)=={"playlists":[]}
        assert req(by_library)==dict(results=[],limit=0,page=0,total=0)
        req(f"libraries/{denied}/playlists",status=404)
        req(lists,body=dict(name="无权",libraryId=denied),status=404)
        req(lists,body=dict(name=" ",libraryId=library),status=400)
        for invalid in (members(outside),members(inaccessible),members(item,item),members(hidden),
                        [dict(libraryItemId=item,episodeId="podcast")]):
            req(lists,body=dict(name="无效",libraryId=library,items=invalid),status=400)
        empty = req(lists,body=dict(libraryId=library,name="A"))
        assert empty["items"]==[] and empty["userId"]==actor and empty["libraryId"]==library
        assert req(by_library)["results"] == [empty]
        saved = req(lists,body=dict(libraryId=library,name="B",description="默认",items=members(six,item)))
        path = lists + "/" + saved["id"]
        assert order(saved)==[six,item] and req(path)==saved
        assert req(lists)["playlists"] == [empty,saved]
        assert req(by_library+"?limit=1&page=1") == dict(results=[saved],limit=1,page=1,total=2)
        assert req(by_library+"?limit=1&page=9")["total"]==2
        assert req(base+"?include=filterdata")["numUserPlaylists"]==2
        assert req(f"libraries/{alt}/playlists")["total"]==0
        assert req(lists,other)["playlists"]==[]
        req(path,other,status=404)
        req(path,other,method="DELETE",status=404)
        req(path,other,method="PATCH",body=dict(name="other"),status=404)
        req(path+"/batch/add",other,body={"items":members(nine)},status=404)
        req(path+"/item", body=members(outside)[0],status=400)
        req(path+"/batch/add",body=dict(items=members(nine,outside)),status=400)
        assert req(path)==saved
        req(path+"/item",body=members(six)[0],status=400)
        assert req(path+"/batch/remove",body=dict(items=members(nine)))==saved
        assert order(req(path+"/item",body=members(nine)[0]))==[six,item,nine]
        changed = req(path,method="PATCH",body=dict(name="我的书单",description=None,items=members(item,six,nine)))
        assert changed["name"]=="我的书单" and changed["description"] is None and order(changed)==[item,six,nine]
        assert changed["lastUpdate"]>=saved["lastUpdate"] and changed["createdAt"]==saved["createdAt"]
        assert order(req(path+"/item/"+six, method="DELETE"))==[item,nine]
        assert order(req(path+"/batch/add",body=dict(items=members(six,nine))))==[item,nine,six]
        assert order(req(path+"/batch/remove",body=dict(items=members(nine))))==[item,six]
        assert req(path+"/batch/remove",body=dict(items=members(item,six)))["items"]==[]
        req(path,status=404)
        req(lists+"/"+empty["id"],method="DELETE")
        assert req(lists)["playlists"]==[]
        assert req(base+"?include=filterdata")["numUserPlaylists"]==0
        print("ABS scoped playlists, empty lists, paging, order, single/batch edits and access checks passed")

        # A round trip through the native API includes revision conflicts and
        # preserves the positions of temporarily hidden books.
        existing = str(uuid.uuid4())
        c.request(named+"/"+existing,native,method="PUT",body=dict(
            expected_revision=0,name="跨端读写",item_ids=[item,six,nine]))
        path = lists+"/"+existing
        assert order(req(path))==[item,six,nine]
        sql(f"UPDATE catalog_items SET hidden=true WHERE item_id='{six}'")
        assert order(req(path))==[item,nine]
        assert order(req(path,method="PATCH",body=dict(items=members(nine,item)))) == [nine,item]
        req(path+"/item/"+six,method="DELETE",status=404)
        req(path,method="PATCH",body=dict(items=members(nine,six,item)),status=400)
        c.request(named+"/"+existing,native,method="PUT",body=dict(
            expected_revision=1,name="过期",item_ids=[]),status=409)
        sql(f"UPDATE catalog_items SET hidden=false WHERE item_id='{six}'")
        assert order(req(path))==[nine,six,item]
        assert order(req(path+"/batch/add",body=dict(items=members(item))))==[nine,six,item]
        response, = c.request(named+"?collection_id="+existing,native)["items"]
        assert response["revision"]==2
        another = req(lists,body=dict(name="新书单",libraryId=alt,items=members(outside)))
        assert c.request(named+"?collection_id="+another["id"],native)["items"][0]["name"]=="新书单"
        req("playlists/"+str(uuid.UUID(int=0)),status=404)
        assert len(req(lists)["playlists"])==2
        assert len(req(by_library)["results"])==1
        # Read revocation affects even previously known IDs and embedded results.
        sql(f"UPDATE library_grants SET can_read=false WHERE user_id='{actor}' AND library_id='{library}'")
        req(path,status=404)
        req(by_library,status=404)
        req(path,method="DELETE",status=404)
        req(write,body=dict(time=1,title="失权"),status=404)
        req(marks+"/"+item,status=404)
        assert req(marks)["bookmarks"] == req("me")["bookmarks"] == []
        assert req(lists)["playlists"] == [another]
        assert req(works)["numBooks"]==1
        sql(f"UPDATE library_grants SET can_read=false WHERE user_id='{actor}' AND library_id='{alt}'")
        req(works,status=404)
        c.raw("/abs/api/"+details+"/image",token,status=404)
        assert not req(lists)["playlists"]
        sql(f"UPDATE library_grants SET can_read=true WHERE user_id='{actor}'")
        assert req(marks)["bookmarks"] and len(req(lists)["playlists"])==2
        login2 = c.request("/abs/auth/refresh", method="POST", headers={"x-refresh-token":login["refreshToken"]})
        assert login2["user"]["bookmarks"] == req(marks,login2["user"]["accessToken"])["bookmarks"]
        token = login2["user"]["accessToken"]
        sql("UPDATE builtin_plugins SET enabled=false WHERE id='audiobookshelf'")
        for route in (marks,write,works,by_library,lists,path):
            c.raw("/abs/api/"+route,token,status=404)
        sql("UPDATE builtin_plugins SET enabled=true WHERE id='audiobookshelf'")
    with server(work,env) as c:
        token = c.login("trial",password,abs_client=True)
        assert len(req(marks)["bookmarks"])==6
        assert order(req(path))==[nine,six,item]
        assert len(req(lists)["playlists"])==2
    print("0059 upgrade, native round trip, revisions, hidden members, grant recovery and restart passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-abs-") as directory:
        work = Path(directory)
        with cluster(work, through=59) as settings:
            check(work, *settings)
