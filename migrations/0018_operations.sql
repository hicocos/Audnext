ALTER TABLE libraries ADD COLUMN review_new_items boolean NOT NULL DEFAULT false;
ALTER TABLE catalog_items ADD COLUMN publication text NOT NULL DEFAULT 'published'
    CHECK (publication IN ('draft','published','hidden','removed'));

UPDATE catalog_items SET publication='hidden' WHERE hidden;
ALTER TABLE catalog_items ADD CONSTRAINT item_publication_reader_gate
    CHECK (hidden=(publication<>'published'));

-- The existing hidden bit remains the reader gate and drives session revocation.
CREATE FUNCTION sync_item_publication() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.publication='published' THEN
            IF NEW.hidden THEN
                NEW.publication='hidden';
            ELSIF (SELECT review_new_items FROM libraries WHERE library_id=NEW.library_id) THEN
                NEW.publication='draft';
            END IF;
        END IF;
    ELSIF NEW.publication=OLD.publication AND NEW.hidden<>OLD.hidden THEN
        NEW.publication=CASE WHEN NEW.hidden THEN 'hidden' ELSE 'published' END;
    END IF;
    NEW.hidden=NEW.publication<>'published';
    RETURN NEW;
END $$;
CREATE TRIGGER item_publication BEFORE INSERT OR UPDATE OF publication,hidden ON catalog_items
FOR EACH ROW EXECUTE FUNCTION sync_item_publication();

CREATE TABLE operations_queue (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    paused boolean NOT NULL DEFAULT false
);
INSERT INTO operations_queue DEFAULT VALUES;

ALTER TABLE feedback
    ADD COLUMN source text NOT NULL DEFAULT 'legacy' CHECK (source IN ('legacy','personal','detail','player')),
    ADD COLUMN category text NOT NULL DEFAULT 'general' CHECK (category IN ('playback','metadata','dispute','general')),
    ADD COLUMN media_version_id uuid,
    ADD FOREIGN KEY (item_id,media_version_id) REFERENCES media_versions(item_id,version_id),
    ADD CHECK (media_version_id IS NULL OR item_id IS NOT NULL),
    ADD COLUMN error_code text CHECK (error_code ~ '^[A-Z][A-Z0-9_]{0,63}$'),
    ADD COLUMN related_request_id uuid,
    ADD COLUMN status text NOT NULL DEFAULT 'open' CHECK (status IN ('open','working','resolved')),
    ADD COLUMN revision bigint NOT NULL DEFAULT 1,
    ADD COLUMN reply text CHECK (char_length(reply) BETWEEN 1 AND 2000),
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    ADD COLUMN job_id uuid REFERENCES scan_jobs;
CREATE INDEX feedback_inbox ON feedback(status,category,created_at DESC,feedback_id DESC);
CREATE INDEX feedback_retention ON feedback(updated_at,feedback_id);

CREATE TABLE feedback_notifications (
    notification_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    feedback_id uuid NOT NULL REFERENCES feedback ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users,
    feedback_revision bigint NOT NULL,
    status text NOT NULL CHECK (status IN ('open','working','resolved')),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    read_at timestamptz,
    UNIQUE (feedback_id,feedback_revision)
);
CREATE INDEX feedback_notifications_inbox ON feedback_notifications(user_id,notification_id);
CREATE INDEX feedback_notifications_expiry ON feedback_notifications(created_at,notification_id);

CREATE TABLE notification_deliveries (
    notification_id uuid PRIMARY KEY REFERENCES feedback_notifications ON DELETE CASCADE,
    state text NOT NULL CHECK (state IN ('queued','sending','delivered','failed','capacity')),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 4),
    due_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    lease_id uuid,
    lease_until timestamptz,
    error_code text,
    CHECK ((state='sending')=(lease_id IS NOT NULL AND lease_until IS NOT NULL))
);
CREATE INDEX notification_delivery_queue ON notification_deliveries(due_at,notification_id)
    WHERE state IN ('queued','sending');
CREATE TABLE notification_attempts (
    notification_id uuid NOT NULL REFERENCES notification_deliveries ON DELETE CASCADE,
    lease_id uuid NOT NULL,
    attempt integer NOT NULL CHECK (attempt BETWEEN 1 AND 4),
    started_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    ended_at timestamptz,
    result text,
    PRIMARY KEY (notification_id,lease_id)
);

CREATE INDEX playback_events_operations_window ON playback_events(committed_at) WHERE entry IS NOT NULL;
CREATE INDEX playback_sessions_retention ON playback_sessions(sync_deadline_at,session_id);
CREATE INDEX playback_batches_session ON playback_batches(session_id,batch_id);
CREATE INDEX playback_events_session_batch ON playback_events(session_id,batch_id);

CREATE FUNCTION expire_operations_resources() RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE
    notifications_count integer;
    feedback_count integer;
    sessions_count integer;
    events_count integer;
    batches_count integer;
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
    )
    DELETE FROM playback_batches b USING selected x WHERE (b.user_id,b.batch_id)=(x.user_id,x.batch_id);
    GET DIAGNOSTICS batches_count=ROW_COUNT;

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
        'events',events_count,'batches',batches_count);
END $$;
REVOKE ALL ON FUNCTION expire_operations_resources() FROM PUBLIC;

CREATE INDEX catalog_operations_page ON catalog_items(library_id,item_id);
CREATE INDEX catalog_duplicate_key ON catalog_items(library_id,title_key,item_id);
CREATE TABLE featured_books (
    item_id uuid PRIMARY KEY REFERENCES catalog_items,
    topic text NOT NULL CHECK (char_length(topic) BETWEEN 1 AND 120),
    featured_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
CREATE INDEX featured_books_page ON featured_books(topic,item_id);

ALTER TABLE scan_jobs ADD COLUMN target_item_id uuid REFERENCES catalog_items;
ALTER TABLE scan_jobs ADD CHECK (target_item_id IS NULL OR kind='scan');

ALTER TABLE scan_jobs DROP CONSTRAINT job_kind_parameters, DROP CONSTRAINT job_lane_slot,
    ADD CONSTRAINT job_kind_parameters CHECK (
        (kind='scan' AND mode IN ('full','incremental') AND library_id IS NOT NULL
            AND version_id IS NULL AND generation_spec IS NULL)
        OR (kind IN ('prebuild','on_demand') AND mode IN ('mp4','hls') AND library_id IS NOT NULL
            AND version_id IS NOT NULL AND generation_spec IS NOT NULL AND jsonb_typeof(generation_spec)='object')
        OR (kind='cleanup' AND mode IN ('derived_cache','orphan_attempts') AND library_id IS NULL
            AND version_id IS NULL AND generation_spec IS NULL)
        OR (kind='catalog_batch' AND mode='tags' AND library_id IS NOT NULL
            AND version_id IS NULL AND generation_spec IS NOT NULL AND jsonb_typeof(generation_spec)='object')),
    ADD CONSTRAINT job_lane_slot CHECK (slot IS NULL OR
        (kind IN ('scan','catalog_batch') AND slot BETWEEN 1 AND 32) OR
        (kind='on_demand' AND slot BETWEEN 33 AND 64) OR
        (kind IN ('prebuild','cleanup') AND slot BETWEEN 65 AND 96));

CREATE TABLE catalog_batch_previews (
    preview_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    actor uuid NOT NULL REFERENCES users,
    library_id uuid NOT NULL REFERENCES libraries,
    snapshot jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    job_id uuid UNIQUE REFERENCES scan_jobs
);
CREATE INDEX catalog_batch_preview_expiry ON catalog_batch_previews(created_at);
CREATE INDEX catalog_batch_preview_actor ON catalog_batch_previews(actor,created_at);
CREATE TABLE catalog_batch_results (
    job_id uuid NOT NULL REFERENCES scan_jobs,
    item_id uuid NOT NULL REFERENCES catalog_items,
    expected_revision bigint NOT NULL,
    revision bigint,
    state text NOT NULL CHECK (state IN ('saved','revision_conflict','authorization_changed')),
    generation bigint NOT NULL,
    PRIMARY KEY (job_id,item_id)
);

CREATE FUNCTION lock_catalog_batch_actor(actor_id uuid,library uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM 1 FROM users WHERE user_id=actor_id AND disabled_at IS NULL FOR NO KEY UPDATE;
    IF NOT FOUND THEN RETURN false; END IF;
    RETURN EXISTS (SELECT FROM library_grants WHERE user_id=actor_id AND library_id=library
                  AND COALESCE(can_edit,can_manage));
END $$;
REVOKE ALL ON FUNCTION lock_catalog_batch_actor(uuid,uuid) FROM PUBLIC;

CREATE FUNCTION expire_catalog_batch_previews() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
    DELETE FROM catalog_batch_previews WHERE preview_id IN (
        SELECT preview_id FROM catalog_batch_previews WHERE created_at<statement_timestamp()-interval '1 hour'
        ORDER BY created_at LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;
REVOKE ALL ON FUNCTION expire_catalog_batch_previews() FROM PUBLIC;

CREATE TABLE user_presence (
    user_id uuid NOT NULL REFERENCES users,
    device_id uuid NOT NULL REFERENCES devices,
    seen_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    PRIMARY KEY (user_id,device_id)
);
CREATE INDEX user_presence_expiry ON user_presence(seen_at);
CREATE FUNCTION expire_user_presence() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
    DELETE FROM user_presence WHERE (user_id,device_id) IN (
        SELECT user_id,device_id FROM user_presence
        WHERE seen_at<statement_timestamp()-interval '1 day' ORDER BY seen_at
        LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;
REVOKE ALL ON FUNCTION expire_user_presence() FROM PUBLIC;

CREATE FUNCTION erase_operations_data() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM user_presence WHERE user_id=NEW.user_id;
    DELETE FROM catalog_batch_previews WHERE actor=NEW.user_id;
    RETURN NULL;
END $$;
CREATE TRIGGER erase_operations_data AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION erase_operations_data();
CREATE INDEX account_events_action_page ON account_events(action,event_id DESC);
