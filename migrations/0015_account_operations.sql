ALTER TABLE users ADD COLUMN disabled_at timestamptz,
    ADD COLUMN erased_at timestamptz,
    ADD COLUMN closure_requested_at timestamptz,
    ADD COLUMN closure_decided_at timestamptz,
    ADD COLUMN preferences jsonb NOT NULL DEFAULT '{"theme":"system","font_size":100}',
    ADD COLUMN totp_key bytea,
    ADD COLUMN totp_step bigint NOT NULL DEFAULT -1;
ALTER TABLE credential_families ADD COLUMN second_factor boolean NOT NULL DEFAULT false;
ALTER TABLE library_grants ADD COLUMN can_play boolean,
    ADD COLUMN can_edit boolean,
    ADD COLUMN can_publish boolean;
ALTER TABLE catalog_items ADD COLUMN hidden boolean NOT NULL DEFAULT false;

CREATE TABLE administrator_initialization (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    initialized_at timestamptz NOT NULL DEFAULT now()
);
INSERT INTO administrator_initialization SELECT true FROM users WHERE is_operator LIMIT 1;

CREATE TABLE site_rules (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    name text NOT NULL DEFAULT '有声书库' CHECK (char_length(name) BETWEEN 1 AND 100),
    announcement text NOT NULL DEFAULT '' CHECK (char_length(announcement) <= 500),
    help text NOT NULL DEFAULT '' CHECK (char_length(help) <= 300),
    contact text NOT NULL DEFAULT '' CHECK (char_length(contact) <= 200),
    registration text NOT NULL DEFAULT 'invite' CHECK (registration IN ('closed', 'invite', 'open')),
    maintenance boolean NOT NULL DEFAULT false,
    default_library uuid REFERENCES libraries,
    default_download boolean NOT NULL DEFAULT false CHECK (NOT default_download OR default_library IS NOT NULL),
    device_limit integer NOT NULL DEFAULT 20 CHECK (device_limit BETWEEN 1 AND 100),
    playback_limit integer NOT NULL DEFAULT 8 CHECK (playback_limit BETWEEN 1 AND 100),
    download_limit integer NOT NULL DEFAULT 3 CHECK (download_limit BETWEEN 1 AND 20),
    download_seconds integer NOT NULL DEFAULT 300 CHECK (download_seconds BETWEEN 10 AND 1800),
    scan_queue integer NOT NULL DEFAULT 64 CHECK (scan_queue BETWEEN 1 AND 1000),
    transcode_queue integer NOT NULL DEFAULT 32 CHECK (transcode_queue BETWEEN 1 AND 1000),
    sync_batch integer NOT NULL DEFAULT 100 CHECK (sync_batch BETWEEN 1 AND 100),
    admin_batch integer NOT NULL DEFAULT 20 CHECK (admin_batch BETWEEN 1 AND 50)
);
INSERT INTO site_rules DEFAULT VALUES;

CREATE TABLE account_events (
    event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    subject uuid REFERENCES users,
    actor uuid REFERENCES users,
    action text NOT NULL,
    details jsonb NOT NULL DEFAULT '{}',
    occurred_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
CREATE INDEX account_events_subject ON account_events(subject, event_id DESC);
CREATE INDEX account_events_expiry ON account_events(occurred_at);

CREATE TABLE invitations (
    invite_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash)=32),
    created_by uuid NOT NULL REFERENCES users,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    library_id uuid REFERENCES libraries,
    can_download boolean NOT NULL CHECK (NOT can_download OR library_id IS NOT NULL),
    max_uses integer NOT NULL CHECK (max_uses BETWEEN 1 AND 1000),
    uses integer NOT NULL DEFAULT 0 CHECK (uses BETWEEN 0 AND max_uses),
    revoked_at timestamptz
);
CREATE INDEX invitations_created ON invitations(created_at DESC, invite_id);

CREATE TABLE account_tokens (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash)=32),
    user_id uuid NOT NULL REFERENCES users,
    purpose text NOT NULL CHECK (purpose IN ('password','enrollment','recovery')),
    expires_at timestamptz NOT NULL
);
CREATE INDEX account_tokens_user ON account_tokens(user_id, purpose);

CREATE TABLE metrics_credentials (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash)=32),
    expires_at timestamptz NOT NULL
);

-- A fixed number of buckets bounds state without storing submitted usernames.
CREATE TABLE auth_budgets (
    lane text NOT NULL CHECK (lane IN ('login','join','recover','enroll')),
    bucket integer NOT NULL CHECK (bucket BETWEEN 0 AND 65536),
    window_start bigint NOT NULL,
    attempts integer NOT NULL CHECK (attempts > 0),
    PRIMARY KEY (lane, bucket)
);

CREATE TABLE download_leases (
    user_id uuid NOT NULL REFERENCES users,
    device_id uuid NOT NULL REFERENCES devices,
    version_id uuid NOT NULL REFERENCES media_versions,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (user_id, device_id, version_id)
);
CREATE INDEX playback_user_active ON playback_sessions(user_id, active_until) WHERE NOT closed;
CREATE INDEX devices_user_active ON devices(user_id) WHERE revoked_at IS NULL;

CREATE TABLE account_exports (
    user_id uuid PRIMARY KEY REFERENCES users,
    export_id uuid NOT NULL UNIQUE,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp() + interval '1 hour',
    size_bytes integer CHECK (size_bytes BETWEEN 1 AND 16777216),
    error text CHECK (error = 'record_limit')
);
CREATE INDEX account_exports_pending ON account_exports(created_at) WHERE size_bytes IS NULL AND error IS NULL;
CREATE TABLE account_export_chunks (
    export_id uuid NOT NULL REFERENCES account_exports(export_id) ON DELETE CASCADE,
    chunk_index integer NOT NULL CHECK (chunk_index BETWEEN 0 AND 255),
    data bytea NOT NULL CHECK (octet_length(data) BETWEEN 1 AND 65536),
    PRIMARY KEY (export_id, chunk_index)
);

CREATE TABLE feedback (
    feedback_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users,
    item_id uuid REFERENCES catalog_items,
    message text NOT NULL CHECK (char_length(message) BETWEEN 1 AND 2000),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
CREATE INDEX feedback_user_recent ON feedback(user_id, created_at DESC);

CREATE FUNCTION release_restricted_library() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='DELETE' OR NOT NEW.can_read OR NOT COALESCE(NEW.can_play,true) THEN
        UPDATE playback_sessions s SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
        FROM catalog_items i WHERE s.item_id=i.item_id AND NOT s.closed
          AND s.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    END IF;
    IF TG_OP='DELETE' OR NOT NEW.can_read OR NOT NEW.can_download THEN
        DELETE FROM download_leases d USING media_versions v,catalog_items i
        WHERE d.version_id=v.version_id AND v.item_id=i.item_id
          AND d.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    END IF;
    RETURN NULL;
END $$;
DROP TRIGGER playback_library_revoked ON library_grants;
DROP TRIGGER playback_library_removed ON library_grants;
CREATE TRIGGER restricted_library AFTER UPDATE OF can_read,can_play,can_download OR DELETE ON library_grants
FOR EACH ROW EXECUTE FUNCTION release_restricted_library();

CREATE FUNCTION release_hidden_item() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE playback_sessions SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
        WHERE item_id=NEW.item_id AND NOT closed;
    DELETE FROM download_leases d USING media_versions v
        WHERE d.version_id=v.version_id AND v.item_id=NEW.item_id;
    RETURN NULL;
END $$;
CREATE TRIGGER restricted_item AFTER UPDATE OF hidden ON catalog_items
FOR EACH ROW WHEN (NEW.hidden AND NOT OLD.hidden) EXECUTE FUNCTION release_hidden_item();

-- The application can process an explicit closure without receiving general DELETE rights.
CREATE FUNCTION decide_account_closure(subject uuid, erase boolean) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE users SET closure_decided_at=clock_timestamp()
      WHERE user_id=subject AND NOT is_operator AND erased_at IS NULL
        AND closure_requested_at IS NOT NULL AND closure_decided_at IS NULL;
    IF NOT FOUND THEN RETURN false; END IF;
    IF NOT erase THEN RETURN true; END IF;
    UPDATE users SET disabled_at=COALESCE(disabled_at,clock_timestamp()),erased_at=clock_timestamp(),
        username='erased:'||gen_random_uuid(),password_hash='$argon2id$erased',
        preferences=DEFAULT WHERE user_id=subject;
    DELETE FROM account_tokens WHERE user_id=subject;
    DELETE FROM account_exports WHERE user_id=subject;
    DELETE FROM feedback WHERE user_id=subject;
    DELETE FROM catalog_receipts WHERE user_id=subject;
    DELETE FROM user_shelf WHERE user_id=subject;
    DELETE FROM user_bookmarks WHERE user_id=subject;
    DELETE FROM user_completion WHERE user_id=subject;
    DELETE FROM user_progress WHERE user_id=subject;
    DELETE FROM playback_events WHERE user_id=subject;
    DELETE FROM playback_conflicts WHERE user_id=subject;
    DELETE FROM playback_batches WHERE user_id=subject;
    DELETE FROM playback_branch_progress p USING playback_sessions s
        WHERE p.session_id=s.session_id AND s.user_id=subject;
    DELETE FROM playback_sessions WHERE user_id=subject;
    DELETE FROM download_leases WHERE user_id=subject;
    DELETE FROM credential_families f USING devices d WHERE f.device_id=d.device_id AND d.user_id=subject;
    DELETE FROM devices WHERE user_id=subject;
    DELETE FROM library_grants WHERE user_id=subject;
    RETURN true;
END $$;
REVOKE ALL ON FUNCTION decide_account_closure(uuid,boolean) FROM PUBLIC;

-- One atomic bounded export per worker tick. A failed worker leaves the request queued.
CREATE FUNCTION run_account_export() RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE
    subject uuid;
    artifact uuid;
    output bytea;
BEGIN
    SELECT e.user_id,e.export_id INTO subject,artifact FROM account_exports e
        WHERE e.expires_at>statement_timestamp() AND e.size_bytes IS NULL AND e.error IS NULL
        ORDER BY e.created_at,e.user_id LIMIT 1 FOR UPDATE SKIP LOCKED;
    IF NOT FOUND THEN RETURN false; END IF;
    WITH progress AS (
        SELECT item_id,revision,position FROM user_progress WHERE user_id=subject ORDER BY item_id LIMIT 2001
    ), bookmarks AS (
        SELECT bookmark_id,item_id,revision,position,note,updated_at FROM user_bookmarks
            WHERE user_id=subject ORDER BY bookmark_id LIMIT 2001
    ), history AS (
        SELECT item_id,entry,listened_ms,committed_at,event_id FROM playback_events
            WHERE user_id=subject AND entry IS NOT NULL ORDER BY committed_at,event_id LIMIT 2001
    )
    SELECT convert_to((CASE WHEN greatest(
        (SELECT count(*) FROM progress),(SELECT count(*) FROM bookmarks),(SELECT count(*) FROM history)
    )<=2000 THEN jsonb_build_object('format_version',1,'user_id',subject,
        'progress',COALESCE((SELECT jsonb_agg(to_jsonb(p) ORDER BY item_id) FROM progress p),'[]'),
        'bookmarks',COALESCE((SELECT jsonb_agg(to_jsonb(b) ORDER BY bookmark_id) FROM bookmarks b),'[]'),
        'history',COALESCE((SELECT jsonb_agg(to_jsonb(h) ORDER BY committed_at,event_id) FROM history h),'[]')
    ) END)::text,'UTF8') INTO output;
    IF output IS NULL OR octet_length(output)>16777216 THEN
        UPDATE account_exports SET error='record_limit' WHERE user_id=subject;
    ELSE
        INSERT INTO account_export_chunks(export_id,chunk_index,data)
        SELECT artifact,n,substring(output FROM n*65536+1 FOR 65536)
            FROM generate_series(0,(octet_length(output)-1)/65536) n;
        UPDATE account_exports SET size_bytes=octet_length(output) WHERE user_id=subject;
    END IF;
    RETURN true;
END $$;
REVOKE ALL ON FUNCTION run_account_export() FROM PUBLIC;

CREATE FUNCTION expire_account_resources() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
    DELETE FROM account_exports WHERE user_id IN
        (SELECT user_id FROM account_exports WHERE expires_at<statement_timestamp() LIMIT 50 FOR UPDATE SKIP LOCKED);
    DELETE FROM download_leases WHERE (user_id,device_id,version_id) IN
        (SELECT user_id,device_id,version_id FROM download_leases WHERE expires_at<statement_timestamp() LIMIT 100 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_events WHERE event_id IN
        (SELECT event_id FROM account_events WHERE occurred_at<statement_timestamp()-interval '180 days' LIMIT 200 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_tokens WHERE token_hash IN
        (SELECT token_hash FROM account_tokens WHERE expires_at<statement_timestamp() LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;
REVOKE ALL ON FUNCTION expire_account_resources() FROM PUBLIC;
CREATE INDEX account_exports_expiry ON account_exports(expires_at);
CREATE INDEX account_tokens_expiry ON account_tokens(expires_at);
CREATE INDEX download_leases_expiry ON download_leases(expires_at);
