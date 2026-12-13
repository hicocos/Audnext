-- Run with psql -v ON_ERROR_STOP=1 against a migrated disposable database as
-- the migration owner. All rows, including the test account, are rolled back.
BEGIN;
SET LOCAL plpgsql.check_asserts = on;
DO $$
DECLARE
    account uuid := gen_random_uuid();
    primary_group uuid;
    small_group uuid := gen_random_uuid();
    other_group uuid := gen_random_uuid();
    baseline record;
    effective record;
BEGIN
    SELECT group_id INTO STRICT primary_group FROM access_groups
        WHERE is_default AND retired_at IS NULL;
    INSERT INTO users (user_id, username, password_hash)
        VALUES (account, 'fixture-' || account, '$argon2id$test');
    SELECT * INTO STRICT baseline FROM account_limits(account);
    ASSERT baseline.device_limit IS NOT NULL;
    ASSERT baseline.device_limit = (SELECT device_limit FROM access_group_limits WHERE group_id = primary_group);
    ASSERT NOT EXISTS (SELECT FROM access_group_members WHERE user_id = account);
    ASSERT NOT EXISTS (SELECT FROM library_grants WHERE user_id = account);

    INSERT INTO access_groups (group_id, name) VALUES
        (small_group, 'fixture-' || small_group), (other_group, 'fixture-' || other_group);
    ASSERT (SELECT count(*) FROM access_group_limits l
            WHERE l.group_id IN (small_group, other_group)
              AND to_jsonb(l) - 'group_id' - 'revision' = to_jsonb(baseline)) = 2;

    UPDATE access_group_limits SET
        device_limit=2, playback_limit=3, download_limit=1, download_seconds=400,
        scan_queue=5, transcode_queue=12, sync_batch=7, admin_batch=20
    WHERE group_id=small_group;
    UPDATE access_group_limits SET
        device_limit=4, playback_limit=1, download_limit=3, download_seconds=80,
        scan_queue=9, transcode_queue=5, sync_batch=11, admin_batch=8
    WHERE group_id=other_group;
    SELECT * INTO STRICT effective FROM account_limits(account);
    ASSERT effective = baseline;

    INSERT INTO access_group_members (group_id,user_id) VALUES (small_group,account);
    SELECT * INTO STRICT effective FROM account_limits(account);
    ASSERT effective = ROW(2,3,1,400,5,12,7,20), 'default must not override explicit memberships';
    INSERT INTO access_group_members (group_id,user_id) VALUES (other_group,account);
    SELECT * INTO STRICT effective FROM account_limits(account);
    ASSERT effective = ROW(4,3,3,400,9,12,11,20), 'combine each field separately';
    UPDATE access_group_limits SET playback_limit=1 WHERE group_id=small_group;
    SELECT * INTO STRICT effective FROM account_limits(account);
    ASSERT effective = ROW(4,1,3,400,9,12,11,20), 'changed limits must immediately apply';

    UPDATE access_groups SET retired_at=clock_timestamp() WHERE group_id=small_group;
    SELECT * INTO STRICT effective FROM account_limits(account);
    ASSERT effective = ROW(4,1,3,80,9,5,11,8), 'retired groups must not contribute';
    DELETE FROM access_group_members WHERE user_id=account;
    SELECT * INTO STRICT effective FROM account_limits(account);
    ASSERT effective = baseline;
    ASSERT NOT EXISTS (SELECT FROM library_grants WHERE user_id = account);
END $$;
ROLLBACK;
