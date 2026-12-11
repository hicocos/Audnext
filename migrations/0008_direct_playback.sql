CREATE TABLE media_formats (
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    stream_index integer NOT NULL CHECK (stream_index >= 0),
    container text NOT NULL,
    codec text NOT NULL,
    content_type text,
    FOREIGN KEY (sha256, size_bytes) REFERENCES media_contents,
    PRIMARY KEY (sha256, size_bytes, stream_index)
);

CREATE TABLE playback_sessions (
    session_id uuid PRIMARY KEY,
    branch_id uuid NOT NULL UNIQUE,
    user_id uuid NOT NULL REFERENCES users,
    device_id uuid NOT NULL REFERENCES devices,
    item_id uuid NOT NULL,
    version_id uuid NOT NULL,
    initial_base_revision bigint NOT NULL,
    base_revision bigint NOT NULL,
    start_position jsonb NOT NULL,
    last_position jsonb NOT NULL,
    next_sequence bigint NOT NULL DEFAULT 1,
    active_until timestamptz NOT NULL,
    sync_deadline_at timestamptz NOT NULL,
    closed boolean NOT NULL DEFAULT false,
    target_id uuid,
    target_position jsonb,
    conflict_id uuid,
    FOREIGN KEY (item_id, version_id) REFERENCES media_versions (item_id, version_id),
    CHECK ((target_id IS NULL) = (target_position IS NULL))
);

CREATE TABLE user_progress (
    user_id uuid NOT NULL REFERENCES users,
    item_id uuid NOT NULL REFERENCES catalog_items,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision BETWEEN 0 AND 9007199254740991),
    position jsonb,
    PRIMARY KEY (user_id, item_id)
);
CREATE TABLE user_completion (
    user_id uuid NOT NULL REFERENCES users,
    item_id uuid NOT NULL REFERENCES catalog_items,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision BETWEEN 0 AND 9007199254740991),
    completed boolean NOT NULL DEFAULT false,
    PRIMARY KEY (user_id, item_id)
);
CREATE TABLE user_bookmarks (
    bookmark_id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users,
    item_id uuid NOT NULL REFERENCES catalog_items,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991),
    position jsonb NOT NULL,
    note text NOT NULL CHECK (char_length(note) <= 2048),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX user_bookmarks_page ON user_bookmarks (user_id, item_id, updated_at DESC, bookmark_id DESC);

CREATE TABLE playback_batches (
    user_id uuid NOT NULL REFERENCES users,
    batch_id uuid NOT NULL,
    session_id uuid NOT NULL REFERENCES playback_sessions,
    request_sha256 bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
    response jsonb NOT NULL,
    PRIMARY KEY (user_id, batch_id)
);
CREATE TABLE playback_events (
    user_id uuid NOT NULL REFERENCES users,
    event_id uuid NOT NULL,
    batch_id uuid NOT NULL,
    session_id uuid NOT NULL REFERENCES playback_sessions,
    item_id uuid NOT NULL REFERENCES catalog_items,
    sequence bigint NOT NULL,
    request_sha256 bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
    listened_ms integer,
    entry jsonb,
    committed_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((listened_ms IS NULL) = (entry IS NULL)),
    CHECK (listened_ms BETWEEN 1 AND 120000),
    PRIMARY KEY (user_id, event_id),
    UNIQUE (session_id, sequence),
    FOREIGN KEY (user_id, batch_id) REFERENCES playback_batches DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX playback_history_page ON playback_events (user_id, item_id, committed_at DESC, event_id DESC)
    WHERE entry IS NOT NULL;
CREATE TABLE playback_conflicts (
    conflict_id uuid PRIMARY KEY,
    user_id uuid NOT NULL,
    batch_id uuid NOT NULL,
    candidate jsonb NOT NULL,
    FOREIGN KEY (user_id, batch_id) REFERENCES playback_batches,
    UNIQUE (user_id, batch_id)
);

CREATE INDEX playback_sessions_device_open ON playback_sessions (device_id) WHERE NOT closed;
CREATE INDEX playback_sessions_user_open ON playback_sessions (user_id, item_id) WHERE NOT closed;

CREATE FUNCTION close_revoked_playback_device() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE playback_sessions SET closed = true, target_id = NULL, target_position = NULL
    WHERE device_id = NEW.device_id AND NOT closed;
    RETURN NEW;
END $$;
CREATE TRIGGER playback_device_revoked AFTER UPDATE OF revoked_at ON devices
FOR EACH ROW WHEN (OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL)
EXECUTE FUNCTION close_revoked_playback_device();

CREATE FUNCTION close_revoked_playback_library() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE playback_sessions s SET closed = true, target_id = NULL, target_position = NULL
    FROM catalog_items i WHERE s.item_id = i.item_id AND NOT s.closed
    AND s.user_id = OLD.user_id AND i.library_id = OLD.library_id;
    RETURN OLD;
END $$;
CREATE TRIGGER playback_library_revoked AFTER UPDATE OF can_read ON library_grants
FOR EACH ROW WHEN (OLD.can_read AND NOT NEW.can_read)
EXECUTE FUNCTION close_revoked_playback_library();
CREATE TRIGGER playback_library_removed AFTER DELETE ON library_grants
FOR EACH ROW WHEN (OLD.can_read)
EXECUTE FUNCTION close_revoked_playback_library();
