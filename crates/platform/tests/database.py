"""Upgrade a populated cluster, reapply grants and run SQL and Rust database tests."""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile

from backend_support import BIN, REPO, cluster, grant_roles, run, server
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
    run(api, "migrate", env=env)
    assert sql(query, "-U", "ab_api") == before
    run(api, "migrate", env=env)
    grant_roles(sql)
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
