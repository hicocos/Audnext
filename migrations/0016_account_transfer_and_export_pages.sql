-- An edge request owns a transfer while its Nginx worker can still send bytes.
-- The idle lease is a separate, optional continuation reservation.
CREATE TABLE download_transfers (
    request_id uuid PRIMARY KEY,
    edge_id text NOT NULL,
    boot_id uuid NOT NULL,
    worker_pid integer NOT NULL CHECK (worker_pid > 0),
    worker_start bigint NOT NULL CHECK (worker_start >= 0),
    user_id uuid NOT NULL,
    device_id uuid NOT NULL,
    version_id uuid NOT NULL,
    full_bytes bigint CHECK (full_bytes>0)
);
CREATE INDEX download_transfers_account ON download_transfers(user_id,device_id,version_id);
CREATE INDEX download_transfers_edge ON download_transfers(edge_id,boot_id,worker_pid,worker_start);

CREATE VIEW active_account_downloads AS
    SELECT user_id,device_id,version_id FROM download_leases WHERE expires_at>statement_timestamp()
    UNION
    SELECT user_id,device_id,version_id FROM download_transfers;

-- v15 jobs and their published chunks remain readable. At most two successive
-- pages are retained for each account; each page keeps its own expiry.
ALTER TABLE account_exports DROP CONSTRAINT account_exports_pkey,
    ADD PRIMARY KEY (user_id,export_id),
    ADD COLUMN previous_id uuid,
    ADD COLUMN page_number bigint NOT NULL DEFAULT 1 CHECK (page_number > 0),
    ADD COLUMN cursor_state jsonb NOT NULL DEFAULT '{}',
    ADD COLUMN next_cursor_state jsonb,
    ADD UNIQUE NULLS NOT DISTINCT (user_id,previous_id);
UPDATE account_exports SET error=NULL WHERE error='record_limit';
CREATE INDEX user_bookmarks_export_order ON user_bookmarks(user_id,bookmark_id);
CREATE INDEX playback_events_export_order ON playback_events(user_id,event_id) WHERE entry IS NOT NULL;

CREATE OR REPLACE FUNCTION run_account_export() RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE
    job account_exports%ROWTYPE;
    output bytea;
    continuation jsonb;
    page_limit integer := 2000;
BEGIN
    SELECT e.* INTO job FROM account_exports e
        WHERE e.expires_at>statement_timestamp() AND e.size_bytes IS NULL AND e.error IS NULL
        ORDER BY e.created_at,e.user_id LIMIT 1 FOR UPDATE SKIP LOCKED;
    IF NOT FOUND THEN RETURN false; END IF;
    LOOP
        WITH progress AS MATERIALIZED (
            SELECT item_id,revision,position FROM user_progress WHERE user_id=job.user_id
                AND NOT (job.cursor_state ? 'progress_done')
                AND (NOT (job.cursor_state ? 'progress') OR item_id>(job.cursor_state->>'progress')::uuid)
                ORDER BY item_id LIMIT page_limit+1
        ), bookmarks AS MATERIALIZED (
            SELECT bookmark_id,item_id,revision,position,note,updated_at FROM user_bookmarks WHERE user_id=job.user_id
                AND NOT (job.cursor_state ? 'bookmarks_done')
                AND (NOT (job.cursor_state ? 'bookmarks') OR bookmark_id>(job.cursor_state->>'bookmarks')::uuid)
                ORDER BY bookmark_id LIMIT page_limit+1
        ), history AS MATERIALIZED (
            SELECT item_id,entry,listened_ms,committed_at,event_id FROM playback_events
                WHERE user_id=job.user_id AND entry IS NOT NULL AND NOT (job.cursor_state ? 'history_done')
                AND (NOT (job.cursor_state ? 'history') OR event_id>(job.cursor_state->>'history')::uuid)
                ORDER BY event_id LIMIT page_limit+1
        ), boundaries AS (
            SELECT
                (SELECT item_id FROM progress ORDER BY item_id LIMIT 1 OFFSET page_limit-1) AS progress_cut,
                (SELECT bookmark_id FROM bookmarks ORDER BY bookmark_id LIMIT 1 OFFSET page_limit-1) AS bookmark_cut,
                (SELECT event_id FROM history ORDER BY event_id LIMIT 1 OFFSET page_limit-1) AS history_cut,
                (SELECT count(*)>page_limit FROM progress) AS more_progress,
                (SELECT count(*)>page_limit FROM bookmarks) AS more_bookmarks,
                (SELECT count(*)>page_limit FROM history) AS more_history
        )
        SELECT convert_to(jsonb_build_object('format_version',1,'user_id',job.user_id,
            'page_number',job.page_number,'has_more',more_progress OR more_bookmarks OR more_history,
            'progress',COALESCE((SELECT jsonb_agg(to_jsonb(p) ORDER BY item_id) FROM progress p
                WHERE NOT more_progress OR p.item_id<=progress_cut),'[]'),
            'bookmarks',COALESCE((SELECT jsonb_agg(to_jsonb(b) ORDER BY bookmark_id) FROM bookmarks b
                WHERE NOT more_bookmarks OR b.bookmark_id<=bookmark_cut),'[]'),
            'history',COALESCE((SELECT jsonb_agg(to_jsonb(h) ORDER BY committed_at,event_id) FROM history h
                WHERE NOT more_history OR h.event_id<=history_cut),'[]')
        )::text,'UTF8'), CASE WHEN more_progress OR more_bookmarks OR more_history THEN
            (CASE WHEN more_progress THEN jsonb_build_object('progress',progress_cut) ELSE '{"progress_done":true}' END)
            || (CASE WHEN more_bookmarks THEN jsonb_build_object('bookmarks',bookmark_cut) ELSE '{"bookmarks_done":true}' END)
            || (CASE WHEN more_history THEN jsonb_build_object('history',history_cut) ELSE '{"history_done":true}' END)
        END INTO output,continuation FROM boundaries;
        EXIT WHEN octet_length(output)<=16777216 OR page_limit=1;
        page_limit := greatest(1,page_limit/2);
    END LOOP;
    IF octet_length(output)>16777216 THEN
        UPDATE account_exports SET error='record_limit' WHERE export_id=job.export_id;
    ELSE
        INSERT INTO account_export_chunks(export_id,chunk_index,data)
        SELECT job.export_id,n,substring(output FROM n*65536+1 FOR 65536)
            FROM generate_series(0,(octet_length(output)-1)/65536) n;
        UPDATE account_exports SET size_bytes=octet_length(output),next_cursor_state=continuation
            WHERE export_id=job.export_id;
    END IF;
    RETURN true;
END $$;

CREATE OR REPLACE FUNCTION expire_account_resources() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
    DELETE FROM account_exports WHERE export_id IN
        (SELECT export_id FROM account_exports WHERE expires_at<statement_timestamp() LIMIT 50 FOR UPDATE SKIP LOCKED);
    DELETE FROM download_leases WHERE (user_id,device_id,version_id) IN
        (SELECT user_id,device_id,version_id FROM download_leases
         WHERE expires_at<statement_timestamp()
           AND NOT EXISTS (SELECT FROM download_transfers t
                           WHERE (t.user_id,t.device_id,t.version_id)=(download_leases.user_id,download_leases.device_id,download_leases.version_id))
         LIMIT 100 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_events WHERE event_id IN
        (SELECT event_id FROM account_events WHERE occurred_at<statement_timestamp()-interval '180 days' LIMIT 200 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_tokens WHERE token_hash IN
        (SELECT token_hash FROM account_tokens WHERE expires_at<statement_timestamp() LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;
