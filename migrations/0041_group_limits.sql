-- Quota edits use a revision independent of membership edits and invite use.
CREATE TABLE access_group_limits (
    group_id uuid PRIMARY KEY REFERENCES access_groups,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    device_limit integer NOT NULL CHECK (device_limit BETWEEN 1 AND 100),
    playback_limit integer NOT NULL CHECK (playback_limit BETWEEN 1 AND 100),
    download_limit integer NOT NULL CHECK (download_limit BETWEEN 1 AND 20),
    download_seconds integer NOT NULL CHECK (download_seconds BETWEEN 10 AND 1800),
    scan_queue integer NOT NULL CHECK (scan_queue BETWEEN 1 AND 1000),
    transcode_queue integer NOT NULL CHECK (transcode_queue BETWEEN 1 AND 1000),
    sync_batch integer NOT NULL CHECK (sync_batch BETWEEN 1 AND 100),
    admin_batch integer NOT NULL CHECK (admin_batch BETWEEN 1 AND 50)
);
INSERT INTO access_group_limits
    (group_id, device_limit, playback_limit, download_limit, download_seconds,
     scan_queue, transcode_queue, sync_batch, admin_batch)
SELECT group_id, device_limit, playback_limit, download_limit, download_seconds,
       scan_queue, transcode_queue, sync_batch, admin_batch
FROM access_groups CROSS JOIN site_rules;
ALTER TABLE site_rules DROP COLUMN device_limit, DROP COLUMN playback_limit, DROP COLUMN download_limit,
    DROP COLUMN download_seconds, DROP COLUMN scan_queue, DROP COLUMN transcode_queue,
    DROP COLUMN sync_batch, DROP COLUMN admin_batch;

-- Copy the current defaults exactly once. Editing one group never rewrites another.
CREATE FUNCTION initialize_group_limits() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    INSERT INTO access_group_limits
        (group_id, device_limit, playback_limit, download_limit, download_seconds,
         scan_queue, transcode_queue, sync_batch, admin_batch)
    SELECT NEW.group_id, device_limit, playback_limit, download_limit, download_seconds,
           scan_queue, transcode_queue, sync_batch, admin_batch
    FROM access_groups JOIN access_group_limits USING (group_id) WHERE is_default;
    RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION initialize_group_limits() FROM PUBLIC;
CREATE TRIGGER initialize_group_limits AFTER INSERT ON access_groups
    FOR EACH ROW EXECUTE FUNCTION initialize_group_limits();

-- No implicit membership: use the built-in limits only as a fallback for
-- accounts without an active group. Never add its rights to those accounts.
CREATE FUNCTION account_limits(account_id uuid) RETURNS TABLE (
    device_limit int, playback_limit int, download_limit int, download_seconds int,
    scan_queue int, transcode_queue int, sync_batch int, admin_batch int
) LANGUAGE sql STABLE SET search_path = pg_catalog, public AS $$
    WITH assigned AS (
        SELECT m.group_id FROM access_group_members m JOIN access_groups g USING(group_id)
        WHERE m.user_id=account_id AND g.retired_at IS NULL
    ), roles AS (
        SELECT group_id FROM assigned
        UNION ALL
        SELECT group_id FROM access_groups WHERE is_default AND NOT EXISTS (SELECT FROM assigned)
    )
    SELECT max(l.device_limit),max(l.playback_limit),max(l.download_limit),max(l.download_seconds),
           max(l.scan_queue),max(l.transcode_queue),max(l.sync_batch),max(l.admin_batch)
    FROM access_group_limits l JOIN roles USING(group_id)
$$;
REVOKE ALL ON FUNCTION account_limits(uuid) FROM PUBLIC;
CREATE VIEW automatic_scan_limits AS
    SELECT scan_queue FROM access_groups JOIN access_group_limits USING(group_id) WHERE is_default;

-- Shared system capacity and a submitter's personal waiting jobs are counted separately.
ALTER TABLE scan_jobs ADD COLUMN requested_by uuid REFERENCES users;
CREATE INDEX scan_jobs_owner_queue ON scan_jobs(requested_by,kind) WHERE state IN ('queued','retry_wait');
