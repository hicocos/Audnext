"""Run after cargo build --locked. Real app roles, disposable PostgreSQL, synthetic accounts only."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from datetime import date
import json
from pathlib import Path
import secrets
import socket
import tempfile
import time
import urllib.error
import urllib.request
import uuid

from backend_support import BIN, FFMPEG, FFPROBE, cluster, process, run


def check(work, env, sql):
    api = BIN / "audiobook-api"
    root, media = work / "library", work / "media"
    for folder in (root, media / "covers", media / "tracks"):
        folder.mkdir(parents=True)
    (root / ".audiobook-root").write_text(str(uuid.uuid4()))
    run(FFMPEG, "-v", "error", "-f", "lavfi", "-i", "sine=frequency=330:duration=70",
        "-c:a", "libmp3lame", root / "试听.mp3")
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=password)
    run(api, "bootstrap-user", "forever", env=env, input=password)
    library = run(api, "add-library", "operator", "奖励测试", root, env=env).splitlines()[-1]
    sql(f"INSERT INTO scan_jobs(library_id,mode) VALUES('{library}','full')")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env.update(AB_PUBLIC_ORIGIN="https://localhost", AB_API_LISTEN=f"127.0.0.1:{port}",
               AB_WORKER_LISTEN="127.0.0.1:0", AB_SCAN_RECONCILE_SECONDS="0", AB_SCAN_STABLE_MS="0",
               AB_MEDIA_DIR=str(media), AB_FFPROBE=FFPROBE, AB_FFMPEG=FFMPEG)

    def call(path, body=None, token=None, *, method=None, status=200, key=None):
        headers = {"Content-Type": "application/json", "Origin": "https://localhost",
                   "x-return-tokens": "true", "Idempotency-Key": key or str(uuid.uuid4())}
        if token:
            headers["Authorization"] = "Bearer " + token
        req = urllib.request.Request(f"http://127.0.0.1:{port}/api/v1" + path,
            data=json.dumps(body).encode() if body is not None else None, headers=headers, method=method)
        try:
            res = urllib.request.urlopen(req, timeout=10)
        except urllib.error.HTTPError as error:
            res = error
        with res:
            data = res.read()
            value = json.loads(data) if data else None
            assert res.status == status, (path, status, res.status, (value or {}).get("code"))
            return value

    def login(name):
        return call("/auth/login", dict(username=name, password=password, transport="bearer",
                                       device_name="test"))["access_token"]

    with ExitStack() as stack:
        stack.enter_context(process(BIN / "audiobook-worker", env, work / "worker.log"))
        stack.enter_context(process(api, env, work / "api.log"))
        for _ in range(100):
            if sql("SELECT state FROM scan_jobs LIMIT 1") == "succeeded":
                break
            time.sleep(.1)
        else:
            raise TimeoutError("scan")
        operator = login("operator")
        invites = "/admin/invites"
        def issue(n, note="example", **kwargs):
            return call(invites, dict(quantity=n, note=note, membership_days=30), operator,
                        status=201, **kwargs)["batch_id"]

        def batch_url(b):
            return invites + "/batches/" + b

        def codes(b):
            return call(batch_url(b) + "/codes", token=operator, method="POST")["items"]

        batch_key = str(uuid.uuid4())
        a, b = issue(10, key=batch_key), issue(3)
        assert call(invites, token=operator)["statistics"]["active"] == 13
        assert call(invites + "?status=active", token=operator)["total_pages"] == 1
        assert call(invites + "?status=used", token=operator)["total_pages"] == 0
        items = codes(a)
        call(batch_url(a), token=operator, method="DELETE", status=409)
        call("/auth/invite", {"invite": items[0]["code"]}, status=204)
        call("/auth/join", dict(username="reader1", password=password, invite=items[0]["code"]), status=201)
        reader = login("reader1")
        log = call(invites + "/" + items[0]["invite_id"] + "/redemptions", token=operator)
        assert log["total_pages"] == 1 and log["items"][0]["username"] == "reader1"
        call(batch_url(a) + "?revoke=true", token=reader, method="DELETE", status=403)
        target = invites + "/" + items[1]["invite_id"]
        call(target + "?revoke=true", token=operator, method="DELETE", status=204)
        call("/auth/invite", {"invite": items[1]["code"]}, status=422)
        assert len(codes(a)) == 9
        call(batch_url(a) + "?revoke=true", token=operator, method="DELETE", status=204)
        call("/auth/invite", {"invite": items[2]["code"]}, status=422)
        assert len(codes(b)) == 3
        assert call(invites, token=operator)["statistics"]["active"] == 3
        call(invites, dict(quantity=10, note="example", membership_days=30), operator,
             status=409, key=batch_key)
        assert sql("SELECT count(*) FROM access_group_members m JOIN users USING(user_id) WHERE username='reader1'") == "1"
        pending = issue(201, "unfinished")
        held = codes(pending)[0]
        call(invites + "/" + held["invite_id"] + "?revoke=true", token=operator, method="DELETE", status=409)
        assert codes(pending)[0]["status"] == "active"
        call(batch_url(pending) + "?revoke=true", token=operator, method="DELETE", status=204)
        call(batch_url(pending) + "/generate", {"offset": 200}, operator, status=409)
        scope = {"status": "active", "q": "example"}
        preview = call(invites + "/cleanup", scope, operator)
        assert preview["count"] == 3
        call(invites + "/" + codes(b)[0]["invite_id"] + "/revoke", token=operator, method="POST", status=204)
        call(invites + "/cleanup", dict(scope, snapshot=preview["snapshot"]), operator, status=409)
        preview = call(invites + "/cleanup", scope, operator)
        assert preview["count"] == 2
        call(invites + "/cleanup", dict(scope, snapshot=preview["snapshot"]), operator)
        assert [x["status"] for x in codes(b)] == ["revoked"]
        for status, pages in [("revoked", 1), ("active", 0)]:
            result = call(batch_url(b) + "/codes?include_total=true&status=" + status, token=operator, method="POST")
            assert result["total_pages"] == pages
        call(batch_url(b), token=operator, method="DELETE", status=204)
        assert not call(invites, token=operator)["items"]
        print("invites: active single, mixed batch, unfinished cancellation, registration, snapshots, replay passed")

        policy = "/admin/membership-points/policy"
        overview = "/admin/membership-points/overview"
        wallet = "/me/membership-points"
        claim = wallet + "/claim"
        assert not call(policy, token=operator)["enabled"]
        assert call(wallet, token=reader)["membership_status"] == "active"
        rewards = dict(checkin_points=3, streak_bonus=12, listen_minutes=1, listen_points=5,
                       weekly_bonus=10, week_discount=10, month_discount=15, year_discount=20)
        settings = dict(enabled=True, points_per_day=2, rewards=rewards)
        call(policy, dict(settings, rewards=dict(rewards, week_discount=91)), operator, method="PUT", status=422)
        call(policy, settings, reader, method="PUT", status=403)
        call(overview, token=reader, status=403)
        assert call(policy, settings, operator, method="PUT") == settings
        assert call(policy, dict(enabled=True, points_per_day=2), operator, method="PUT") == settings
        info = call(wallet, token=reader)
        today = info["progress"]["day"]
        checkin = dict(task="checkin", day=today)
        listen = dict(task="listening", day=today)
        call(claim, checkin, operator, status=403)
        call(claim, checkin, status=401)
        call(claim, dict(checkin, day="2000-01-01"), reader, status=409)
        call(claim, dict(checkin, points=500), reader, status=422)
        assert call(claim, listen, reader, status=409)["code"] == "LISTENING_GOAL_NOT_MET"
        user = sql("SELECT user_id FROM users WHERE username='reader1'")
        # A previous six-day run and up to four previous goals in this calendar week.
        prior = min(date.fromisoformat(today).weekday(), 4)
        sql(f"""
        INSERT INTO membership_point_events(user_id,kind,idempotency_key,actor,delta,balance_after,
          reason,reward_date,reward_step,reward_bonus,created_at)
        SELECT '{user}', 'checkin',gen_random_uuid(),'{user}',3,3*i,'test',date '{today}'-7+i,i,0,now()-(7-i)*interval '1 day'
          FROM generate_series(1,6) t(i);
        INSERT INTO membership_point_events(user_id,kind,idempotency_key,actor,delta,balance_after,
          reason,reward_date,reward_step,reward_bonus,created_at)
        SELECT '{user}', 'listening',gen_random_uuid(),'{user}',5,18+5*i,'test',date '{today}'-1-{prior}+i,i,0,now()-({prior}+1-i)*interval '1 day'
          FROM generate_series(1,{prior}) t(i);
        UPDATE users SET points_balance=18+5*{prior} WHERE user_id='{user}';
        """)
        start = 18 + prior*5
        with ThreadPoolExecutor(max_workers=4) as executor:
            results = list(executor.map(lambda _: call(claim, checkin, reader), range(6)))
        assert all(info["balance"] == start+15 and info["progress"]["streak"] == 7 for info in results)
        assert sql("SELECT count(*) FROM membership_point_events WHERE reward_date=(now() AT TIME ZONE 'Asia/Shanghai')::date") == "1"
        # One accepted listening interval, a seek and an interval on a previous date.
        sql(f"""DO $$ DECLARE s uuid=gen_random_uuid(); b uuid=gen_random_uuid(); item uuid;
        BEGIN
        INSERT INTO playback_sessions(session_id,branch_id,user_id,device_id,item_id,version_id,
              initial_base_revision,start_position,active_until,sync_deadline_at,closed)
          SELECT s,gen_random_uuid(),'{user}',d.device_id,i.item_id,i.version_id,0,'{{}}',now(),now(),true
          FROM devices d CROSS JOIN catalog_items i WHERE d.user_id='{user}' LIMIT 1 RETURNING item_id INTO item;
        INSERT INTO playback_batches VALUES ('{user}',b,s,sha256(uuid_send(s)),'{{}}');
        INSERT INTO playback_events(user_id,event_id,batch_id,session_id,item_id,sequence,request_sha256,
                                   listened_ms,entry,committed_at,hidden_from_history)
        SELECT '{user}',gen_random_uuid(),b,s,item,i,sha256(uuid_send(s)),
            CASE WHEN i<>2 THEN 60000 END,CASE WHEN i<>2 THEN '{{}}'::jsonb END,
            now()-CASE WHEN i=3 THEN interval '1 day' ELSE interval '0' END,true
          FROM generate_series(1,3) t(i);
        END $$;""")
        expected = start + 15 + 5 + (10 if prior == 4 else 0)
        earned = call(claim, listen, reader)
        assert earned["balance"] == expected
        assert earned["progress"]["listened_ms"] == 60000 and earned["progress"]["listening_claimed"]
        assert call(claim, listen, reader)["balance"] == expected
        renew = "/me/renew-membership"
        quote = dict(days=7, max_points=13)
        call(renew, dict(quote, max_points=12), reader, status=409)
        key = str(uuid.uuid4())
        receipt = call(renew, quote, reader, key=key)
        assert receipt["delta"] == -13 and receipt["balance_after"] == expected-13
        assert call(renew, quote, reader, key=key) == receipt
        stats = call(overview, token=operator)
        assert stats["awarded"] == expected-start and stats["renewed_days"] == 7
        assert stats["checkins"] == stats["listening"] == 1
        call(policy, dict(settings, enabled=False), operator, method="PUT")
        assert call(renew, quote, reader, status=409)["code"] == "POINTS_DISABLED"
        assert call(renew, quote, reader, key=key) == receipt
        assert call(wallet, token=reader)["balance"] == expected-13
        permanent = login("forever")
        assert call(claim, checkin, permanent, status=409)["code"] == "POINTS_DISABLED"
        call(policy, settings, operator, method="PUT")
        assert call(claim, checkin, permanent)["balance"] == 3
        assert call(wallet, token=permanent)["membership_status"] == "permanent"
        assert call(wallet, token=permanent)["progress"]["listening_days"] == 0
        assert call(wallet, token=permanent)["progress"]["listened_ms"] == 0
        account = "/admin/users/" + user + "/points"
        call(account, dict(delta=1000, reason="test only"), operator)
        assert call(renew, dict(days=365, max_points=584), reader)["delta"] == -584
        assert call(renew, dict(days=31, max_points=62), reader)["delta"] == -62
        # The recovery path uses the same server-side price and starts from now.
        sql(f"UPDATE users SET membership_expires_at=now()-interval '1 day' WHERE user_id='{user}'")
        proof = dict(username="reader1", password=password)
        expired = call("/auth/membership-points", proof)
        assert expired["membership_status"] == "grace" and "progress" not in expired
        recovered = call("/auth/renew-membership", dict(proof, days=30, max_points=51))
        assert recovered["delta"] == -51
        assert sql(f"SELECT membership_expires_at>now()+interval '29 days 23 hours' FROM users WHERE user_id='{user}'") == "t"
        assert call(account, token=operator)["balance"] == expected-13+1000-584-62-51
        print("rewards: role limits, concurrency, streak, listening, plans, grace renewal, pause and replay passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-rewards-") as temp:
        with cluster(Path(temp)) as (env, sql):
            check(Path(temp), env, sql)
