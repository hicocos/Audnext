"""Upgrade a populated cluster, reapply grants and run SQL and Rust database tests."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile

from backend_support import BIN, PG, REPO, cluster, grant_roles, run, server
from catalog import seed


def check_release_ledger(sql, version=None):
    """Keep SQLx, the release manifest and the restore tool in sync."""
    tools = runpy.run_path(str(REPO / "deploy/ops/backup.py"))
    ledger = json.loads(sql(tools["LEDGER"]))
    tools["check_ledger"](ledger)
    assert len(ledger) == (version if version is not None else tools["CURRENT_SCHEMA"])


def check_history(work, env, sql):
    # Fingerprint of the version, description and SHA-384 rows produced by v0.1.0.
    history = sql("""
        SELECT json_agg(json_build_array(version, description, encode(checksum, 'hex')) ORDER BY version)
        FROM _sqlx_migrations WHERE version <= 49
    """)
    canonical = json.dumps(json.loads(history), separators=(",", ":")).encode()
    assert hashlib.sha256(canonical).hexdigest() == (
        "4ec26e45e933da96c31ae5db25f41b31d8a7074d26a0d2af04a5fe5ac8c58fc1")
    query = "SELECT * FROM _sqlx_migrations ORDER BY version"
    before = sql(query)
    run(BIN / "audiobook-api", "migrate", env=env)
    assert sql(query) == before

    tools = runpy.run_path(str(REPO / "deploy/ops/backup.py"))
    legacy = work / "legacy"
    legacy.mkdir()
    for name, body in tools["migration_sections"](REPO / "migrations"):
        if int(name[:4]) <= 49:
            (legacy / (name.decode() + ".sql")).write_bytes(body)
    ledger = tools["expected_ledger"](migrations=legacy)
    tools["check_ledger"](ledger)
    ledger[0][1] = "0" * 96
    try:
        tools["check_ledger"](ledger)
    except ValueError:
        pass
    else:
        raise AssertionError("restore accepted an invalid historical checksum")
    print("v0.1.0 migration history, repeat migration and legacy release checks passed", flush=True)


def initial_rows(sql):
    tables = sql("SELECT quote_ident(tablename) FROM pg_tables "
                 "WHERE schemaname='public' AND tablename <> '_sqlx_migrations'").splitlines()
    rows = sql(" UNION ALL ".join(
        f"SELECT '{table}', jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)) FROM public.{table} t "
        "HAVING count(*) > 0" for table in tables))
    data = {name: json.loads(value) for name, value in (line.split("|", 1) for line in rows.splitlines())}
    # Each install generates its own UUID and timestamp. Check references before normalizing.
    group, = data["access_groups"]
    group_id = group.pop("group_id")
    assert group.pop("updated_at") and group["is_default"] and group_id
    assert data["site_rules"][0].pop("default_group_id") == group_id
    assert data["access_group_limits"][0].pop("group_id") == group_id
    return data


def check_bootstrap(env, sql):
    api = BIN / "audiobook-api"

    def database(name):
        sql(f"CREATE DATABASE {name} OWNER ab_owner ENCODING 'UTF8'", "-U", "postgres")
        dsn = env["AB_MIGRATE_DATABASE_URL"].replace("/audiobook?", f"/{name}?")
        assert dsn != env["AB_MIGRATE_DATABASE_URL"]
        return dict(env, PGDATABASE=name, AB_MIGRATE_DATABASE_URL=dsn)

    def schema(config):
        dump = run(PG / "pg_dump", "--schema-only", "--no-owner", env=config)
        # PostgreSQL randomizes the psql restriction key for each dump.
        return [line for line in dump.splitlines() if not line.startswith(("\\restrict ", "\\unrestrict "))]

    # Force the historical path. This includes the old table and its later removal.
    historical = database("historical")

    def replay(query, *args):
        return sql(query, "-d", "historical", *args)

    run(api, "migrate", "--through", "47", env=historical)
    assert replay("SELECT to_regclass('public.featured_books') IS NOT NULL") == "t"
    run(api, "migrate", env=historical)
    grant_roles(replay)
    assert replay("SELECT to_regclass('public.featured_books') IS NULL") == "t"
    assert schema(env) == schema(historical), "bootstrap schema or privileges differ from migration history"
    assert initial_rows(sql) == initial_rows(replay)

    concurrent = database("concurrent_init")

    def admin(query):
        return sql(query, "-d", "concurrent_init", "-U", "postgres")

    admin("CREATE TABLE existing_data (value text); INSERT INTO existing_data VALUES ('preserve')")
    failed = subprocess.run([api, "migrate"], env=concurrent, capture_output=True)
    assert failed.returncode != 0
    assert admin("SELECT value FROM existing_data") == "preserve"
    assert admin("SELECT to_regclass('public._sqlx_migrations') IS NULL") == "t"
    admin("DROP TABLE existing_data")

    # Catch even a short-lived CREATE followed by a DROP. Also inject a late
    # failure once, before retrying with two simultaneous first starts.
    admin("""
        CREATE FUNCTION reject_obsolete_table() RETURNS event_trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF EXISTS (SELECT FROM pg_event_trigger_ddl_commands()
                       WHERE object_identity = 'public.featured_books') THEN
                RAISE EXCEPTION 'obsolete table created';
            END IF;
            IF current_setting('test.fail_init', true) = 'on' AND EXISTS (
                SELECT FROM pg_event_trigger_ddl_commands() WHERE object_identity = 'public.user_shelf'
            ) THEN
                RAISE EXCEPTION 'injected bootstrap failure';
            END IF;
        END $$;
        CREATE EVENT TRIGGER check_initial_tables ON ddl_command_end WHEN TAG IN ('CREATE TABLE')
            EXECUTE FUNCTION reject_obsolete_table();
        ALTER DATABASE concurrent_init SET test.fail_init = 'on';
    """)
    failed = subprocess.run([api, "migrate"], env=concurrent, capture_output=True)
    assert failed.returncode != 0
    assert admin("SELECT count(*) FROM pg_tables WHERE schemaname='public'") == "0"
    admin("ALTER DATABASE concurrent_init RESET test.fail_init")
    with ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(lambda _: run(api, "migrate", env=concurrent), range(2)))
    assert initial_rows(admin) == initial_rows(sql)
    assert admin("SELECT count(*) FROM _sqlx_migrations WHERE version<=49 "
                 "AND success AND execution_time=0") == "49"
    print("Fresh schema, grants, seed rows, transient DDL, rollback and concurrent startup passed", flush=True)


def upgrade(work, env, sql):
    check_release_ledger(sql, 48)
    seed(sql, 60, 3)
    sql("""
        UPDATE media_contents c SET snapshot_installed=CASE WHEN t.ordinal=1 THEN NULL ELSE false END
        FROM media_tracks t JOIN catalog_items i USING(version_id)
        WHERE (c.sha256,c.size_bytes)=(t.sha256,t.size_bytes)
          AND ((t.ordinal=1 AND i.item_id IN (md5('item1')::uuid, md5('item2')::uuid))
            OR (t.ordinal=2 AND i.item_id IN (md5('item2')::uuid, md5('item3')::uuid)));
        INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence)
            SELECT version_id,sha256,size_bytes,'MEDIA_GONE','verified_installation'
            FROM media_tracks WHERE version_id=md5('version3')::uuid AND ordinal=3;
    """)
    query = "SELECT version_id,state FROM media_version_snapshot_states ORDER BY version_id"
    before = sql(query, "-U", "ab_api")
    assert {row.split("|")[1] for row in before.splitlines()} == {
        "faulted", "uninstalled", "unknown", "installed"}
    api = BIN / "audiobook-api"
    # 0049 changed only the existing view. 0050 adds source tables that
    # require the same grant step as a Compose upgrade.
    run(api, "migrate", "--through", "49", env=env)
    assert sql(query, "-U", "ab_api") == before
    run(api, "migrate", "--through", "50", env=env)
    check_release_ledger(sql, 50)
    sql("""
        INSERT INTO users(username,password_hash) VALUES ('upgrade','$argon2id$unusable');
        INSERT INTO user_collections(user_id,collection_id,name,item_ids,revision)
        SELECT user_id,gen_random_uuid(),'旧书单',
            ARRAY(SELECT md5(n::text)::uuid FROM generate_series(100,1,-1) n),9
        FROM users WHERE username='upgrade';
    """)
    collection = "SELECT user_id,collection_id,name,item_ids,revision FROM user_collections"
    saved = sql(collection)
    assert saved and sql("SELECT cardinality(item_ids) FROM user_collections") == "100"
    run(api, "migrate", env=env)
    grant_roles(sql)
    assert saved == sql(collection)
    assert sql("UPDATE user_collections SET item_ids=array_append(item_ids,gen_random_uuid()) "
               "RETURNING cardinality(item_ids)") == "101"
    assert sql(query, "-U", "ab_api") == before
    keyed = (REPO / "crates/platform/queries/page_snapshot.sql").read_text()
    assert sql(f"SELECT i.version_id,snapshot.state FROM media_versions i {keyed} "
               "ORDER BY i.version_id", "-U", "ab_api") == before
    assert sql(f"SELECT snapshot.state IS NULL FROM (VALUES (NULL::uuid)) i(version_id) {keyed}",
               "-U", "ab_api") == "t"
    check_release_ledger(sql)
    assert sql("SELECT bool_and(success) FROM _sqlx_migrations") == "t"
    with server(work, env):
        print("Upgrade from 0048, snapshot states, privileges and readiness passed", flush=True)


def checks(work, env, sql):
    check_release_ledger(sql)
    check_history(work, env, sql)
    check_bootstrap(env, sql)
    for path in sorted(Path(__file__).parent.glob("*.sql")):
        print("SQL", path.name, flush=True)
        sql(path.read_text())
    url = work / "test-dsn"
    url.touch(mode=0o600)
    url.write_text(env["AB_MIGRATE_DATABASE_URL"])
    env["AUDNEXT_TEST_DATABASE_URL_FILE"] = str(url)
    subprocess.run(["cargo", "test", "--workspace", "--locked", "--", "--include-ignored",
                    "--test-threads=1"], cwd=REPO, env=env, check=True)


if __name__ == "__main__":
    for through, check in [(48, upgrade), (None, checks)]:
        with tempfile.TemporaryDirectory(prefix="audnext-db-") as directory:
            work = Path(directory)
            with cluster(work, through=through) as settings:
                check(work, *settings)
