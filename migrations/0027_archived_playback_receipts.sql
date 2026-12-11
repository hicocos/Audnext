-- Retain only the identity and authorization target of a purged receipt.
-- Its original response, event data and positions are deleted as before.
CREATE TABLE archived_playback_receipts (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    batch_id uuid NOT NULL,
    device_id uuid NOT NULL REFERENCES devices ON DELETE CASCADE,
    item_id uuid NOT NULL REFERENCES catalog_items ON DELETE CASCADE,
    archived_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    PRIMARY KEY (user_id,batch_id)
);
CREATE INDEX archived_playback_receipts_retention ON archived_playback_receipts(archived_at,user_id,batch_id);
CREATE INDEX archived_playback_receipts_device ON archived_playback_receipts(device_id);
CREATE INDEX archived_playback_receipts_item ON archived_playback_receipts(item_id);

CREATE OR REPLACE FUNCTION expire_operations_resources() RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE
    notifications_count integer;
    feedback_count integer;
    sessions_count integer;
    events_count integer;
    batches_count integer;
    archived_count integer;
BEGIN
    DELETE FROM feedback_notifications WHERE notification_id IN (
        SELECT notification_id FROM feedback_notifications
          WHERE created_at<statement_timestamp()-interval '90 days'
          ORDER BY created_at,notification_id LIMIT 100 FOR UPDATE SKIP LOCKED);
    GET DIAGNOSTICS notifications_count=ROW_COUNT;
    DELETE FROM feedback WHERE feedback_id IN (
        SELECT feedback_id FROM feedback
          WHERE updated_at<statement_timestamp()-interval '365 days'
          ORDER BY updated_at,feedback_id LIMIT 50 FOR UPDATE SKIP LOCKED);
    GET DIAGNOSTICS feedback_count=ROW_COUNT;

    -- Retain identities until long after the offline branch deadline. Slice
    -- large histories into bounded units before removing their session graph.
    WITH expired AS MATERIALIZED (
        SELECT session_id FROM playback_sessions s
        WHERE s.sync_deadline_at<statement_timestamp()-interval '365 days'
          AND s.active_until<statement_timestamp()
        ORDER BY s.sync_deadline_at,s.session_id LIMIT 8 FOR UPDATE SKIP LOCKED
    ), selected AS MATERIALIZED (
        SELECT e.user_id,e.event_id FROM expired x CROSS JOIN LATERAL (
            SELECT user_id,event_id FROM playback_events WHERE session_id=x.session_id
            ORDER BY sequence LIMIT 200 FOR UPDATE SKIP LOCKED
        ) e LIMIT 200
    )
    DELETE FROM playback_events e USING selected x WHERE (e.user_id,e.event_id)=(x.user_id,x.event_id);
    GET DIAGNOSTICS events_count=ROW_COUNT;

    WITH expired AS MATERIALIZED (
        SELECT session_id FROM playback_sessions s
        WHERE s.sync_deadline_at<statement_timestamp()-interval '365 days'
          AND s.active_until<statement_timestamp()
        ORDER BY s.sync_deadline_at,s.session_id LIMIT 8 FOR UPDATE SKIP LOCKED
    ), selected AS MATERIALIZED (
        SELECT b.user_id,b.batch_id FROM expired x CROSS JOIN LATERAL (
            SELECT user_id,batch_id FROM playback_batches b WHERE session_id=x.session_id
             AND NOT EXISTS (SELECT FROM playback_events e WHERE e.session_id=x.session_id AND e.batch_id=b.batch_id)
             ORDER BY batch_id LIMIT 100 FOR UPDATE SKIP LOCKED
        ) b LIMIT 100
    ), conflicts AS (
        DELETE FROM playback_conflicts c USING selected x WHERE (c.user_id,c.batch_id)=(x.user_id,x.batch_id)
    ), removed AS (
        DELETE FROM playback_batches b USING selected x
          WHERE (b.user_id,b.batch_id)=(x.user_id,x.batch_id)
          RETURNING b.user_id,b.batch_id,b.session_id
    )
    INSERT INTO archived_playback_receipts(user_id,batch_id,device_id,item_id)
        SELECT b.user_id,b.batch_id,s.device_id,s.item_id FROM removed b JOIN playback_sessions s USING(session_id);
    GET DIAGNOSTICS batches_count=ROW_COUNT;

    DELETE FROM archived_playback_receipts a USING (
        SELECT user_id,batch_id FROM archived_playback_receipts
          WHERE archived_at<statement_timestamp()-interval '365 days'
          ORDER BY archived_at,user_id,batch_id LIMIT 100 FOR UPDATE SKIP LOCKED
    ) expired WHERE (a.user_id,a.batch_id)=(expired.user_id,expired.batch_id);
    GET DIAGNOSTICS archived_count=ROW_COUNT;

    WITH expired AS MATERIALIZED (
        SELECT session_id FROM playback_sessions s
        WHERE s.sync_deadline_at<statement_timestamp()-interval '365 days'
          AND s.active_until<statement_timestamp()
          AND NOT EXISTS (SELECT FROM playback_batches b WHERE b.session_id=s.session_id)
        ORDER BY s.sync_deadline_at,s.session_id LIMIT 8 FOR UPDATE SKIP LOCKED
    ), branches AS (
        DELETE FROM playback_branch_progress p USING expired x WHERE p.session_id=x.session_id
    )
    DELETE FROM playback_sessions s USING expired x WHERE s.session_id=x.session_id;
    GET DIAGNOSTICS sessions_count=ROW_COUNT;
    RETURN jsonb_build_object('notifications',notifications_count,'feedback',feedback_count,'sessions',sessions_count,
        'events',events_count,'batches',batches_count,'archived_receipts',archived_count);
END $$;
