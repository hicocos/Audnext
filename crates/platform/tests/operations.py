"""Operations dashboard, reader statistics, permissions, backup samples and queue controls."""
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import secrets
import tempfile

from backend_support import BIN, cluster, run, server
from catalog import seed


def fixture(sql):
    seed(sql, 600, 2)
    sql("""
        INSERT INTO library_grants(library_id,user_id,can_read)
            SELECT md5('library0')::uuid,user_id,true FROM users WHERE username='listener';
        INSERT INTO devices(user_id,name) SELECT user_id,'test' FROM users;
        CREATE TEMP TABLE steps AS SELECT gen_random_uuid() AS session_id,gen_random_uuid() AS batch_id,
            d.user_id,d.device_id,i.item_id,i.version_id
        FROM devices d CROSS JOIN catalog_items i
        WHERE i.item_id IN (md5('item3')::uuid,md5('item4')::uuid,md5('item5')::uuid,md5('item300')::uuid);
        INSERT INTO playback_sessions(session_id,branch_id,user_id,device_id,item_id,version_id,
                                      initial_base_revision,start_position,active_until,sync_deadline_at,closed)
            SELECT session_id,gen_random_uuid(),user_id,device_id,item_id,version_id,
                   0,'{}',now(),now()+interval '1 day',true FROM steps;
        INSERT INTO playback_batches(user_id,batch_id,session_id,request_sha256,response)
            SELECT user_id,batch_id,session_id,sha256(uuid_send(batch_id)),'{}' FROM steps;
        INSERT INTO playback_events(user_id,event_id,batch_id,session_id,item_id,sequence,request_sha256,listened_ms,entry)
            SELECT user_id,gen_random_uuid(),batch_id,session_id,item_id,1,sha256(uuid_send(batch_id)),1000,'{}'
            FROM steps;
        INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence)
            SELECT version_id,sha256,size_bytes,'MEDIA_GONE','verified_installation'
            FROM media_tracks WHERE version_id=md5('version3')::uuid AND ordinal=1;
    """)


def check(work, env, sql):
    password = secrets.token_urlsafe(24)
    api = BIN / "audiobook-api"
    run(api, "bootstrap-user", "trial", "--operator", env=env, input=password)
    run(api, "bootstrap-user", "listener", env=env, input=password)
    fixture(sql)
    status = work / "backup-status.json"
    env.update(AB_BACKUP_STATUS_FILE=str(status))
    with server(work, env) as c:
        operator = c.login("trial", password)
        reader = c.login("listener", password)
        path = "/api/v1/admin/operations"
        mine = "/api/v1/me/listening?days=7&time_zone="
        managed = path + "/listening?days=7&time_zone="
        c.request(path, reader, status=403)
        c.request(managed + "UTC", reader, status=403)
        c.request(mine + "Invalid/Zone", reader, status=400)
        for zone in ("America/New_York", "Asia/Shanghai", "America/New_York"):
            me = c.request(mine + zone, reader)
            assert me["totals"] == dict(listeners=1, books=1, listened_ms=1000)
            assert len(me["series"]) == len(me["previous_series"]) == 7
            team = c.request(managed + zone, operator)
            assert team["totals"] == dict(listeners=2, books=3, listened_ms=6000)
        c.request(mine + "Invalid/Zone&known=true", reader, status=400)
        c.request(mine + "asia/shanghai", reader, status=400)
        sql("DELETE FROM library_grants WHERE user_id=(SELECT user_id FROM users WHERE username='listener')")
        assert c.request(mine + "Asia/Shanghai", reader)["totals"]["listened_ms"] == 0

        dashboard = c.request(path, operator)
        assert dashboard["backup"]["state"] == "no_sample"
        content = dashboard["content"]
        assert content["total"] == 400 and content["hidden"] == 4 and content["playback_unavailable"] == 1
        assert content["playable"] == 395 and content["without_audio"] == 0
        fault = c.request(path + "/playback-faults", operator)
        assert [row["item_id"] for row in fault] == [sql("SELECT md5('item3')::uuid")]
        prefix = "/api/v1/operations/items?library_id=" + sql("SELECT md5('library0')::uuid")
        damaged = c.request(prefix + "&status=playback_unavailable&include_audio=true", operator)
        assert len(damaged) == 1 and damaged[0]["has_audio"] and damaged[0]["item_id"] == fault[0]["item_id"]
        assert not c.request(prefix + "&quality=duplicate", operator)
        assert not c.request(prefix + "&quality=unrecorded", operator)
        assert c.request(prefix + "&status=missing", operator)
        assert not c.request(prefix, reader)
        for paused in (True, True, False):
            assert c.request(path + "/queue", operator, body=dict(paused=paused), method="PUT") == {"paused": paused}
        assert sql("SELECT count(*) FROM account_events WHERE action='operations_queue_changed'") == "2"

        def backup_state():
            return c.request(path, operator)["backup"]["state"]

        now = datetime.now(timezone.utc) - timedelta(seconds=2)
        sample = dict(schema=dashboard["schema"], state="verified", checked_at=now.isoformat(),
                      recoverable_at=(now - timedelta(minutes=5)).isoformat())
        for data, state in [(sample, "verified"), (dict(sample, stale_after_seconds=1), "stale"),
                            (dict(sample, schema=0), "version_mismatch")]:
            status.write_text(json.dumps(data))
            assert backup_state() == state
        status.write_text(json.dumps(sample) + " " * 4096)
        assert backup_state() == "collection_error"
        status.unlink()
        os.mkfifo(status)
        assert backup_state() == "collection_error"
    print("Dashboard, scoped reports, invalid zones, revocation, snapshot faults, queue and backup status passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-operations-") as directory:
        work = Path(directory)
        with cluster(work) as settings:
            check(work, *settings)
