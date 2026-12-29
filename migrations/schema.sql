-- migration: 0001_identity_and_libraries
CREATE TABLE users (
    user_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    username text NOT NULL UNIQUE CHECK (char_length(username) BETWEEN 1 AND 128),
    password_hash text NOT NULL CHECK (password_hash LIKE '$argon2id$%'),
    is_operator boolean NOT NULL DEFAULT false
);

CREATE TABLE devices (
    device_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 128),
    created_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz CHECK (revoked_at >= created_at)
);
CREATE INDEX devices_user_page ON devices (user_id, device_id);

CREATE TABLE libraries (
    library_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 256)
);

CREATE TABLE library_grants (
    user_id uuid NOT NULL REFERENCES users,
    library_id uuid NOT NULL REFERENCES libraries,
    can_read boolean NOT NULL DEFAULT false,
    can_download boolean NOT NULL DEFAULT false,
    can_manage boolean NOT NULL DEFAULT false,
    PRIMARY KEY (user_id, library_id)
);
CREATE INDEX library_grants_library ON library_grants (library_id);
-- migration: 0002_credentials_and_availability
ALTER TABLE libraries ADD COLUMN availability text NOT NULL DEFAULT 'unknown'
    CHECK (availability IN ('online', 'degraded', 'offline', 'unknown'));

CREATE TYPE credential_transport AS ENUM ('web', 'bearer');

CREATE TABLE credential_families (
    family_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    device_id uuid NOT NULL REFERENCES devices,
    transport credential_transport NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz CHECK (revoked_at >= created_at),
    CHECK (expires_at > created_at AND expires_at <= created_at + interval '30 days')
);
CREATE INDEX credential_families_device ON credential_families (device_id, family_id);
CREATE INDEX credential_families_expiry ON credential_families (expires_at);

CREATE TABLE credentials (
    access_hash bytea PRIMARY KEY CHECK (octet_length(access_hash) = 32),
    refresh_hash bytea NOT NULL UNIQUE CHECK (octet_length(refresh_hash) = 32),
    family_id uuid NOT NULL REFERENCES credential_families ON DELETE CASCADE,
    issued_at timestamptz NOT NULL DEFAULT now(),
    access_expires_at timestamptz NOT NULL CHECK (access_expires_at > issued_at),
    consumed_at timestamptz CHECK (consumed_at >= issued_at)
);
CREATE UNIQUE INDEX credentials_current_family ON credentials (family_id) WHERE consumed_at IS NULL;
-- migration: 0003_catalog_order
CREATE COLLATION library_name_order (
    provider = icu,
    locale = 'und-u-ks-level2',
    deterministic = false
);

CREATE INDEX libraries_name_page ON libraries (
    (normalize(name, NFC)) COLLATE library_name_order, library_id
);
CREATE INDEX devices_user_created_page ON devices (user_id, created_at, device_id);
DROP INDEX devices_user_page;
-- migration: 0004_scanning_and_catalog
CREATE TABLE library_roots (
    root_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries,
    absolute_path text NOT NULL UNIQUE CHECK (left(absolute_path, 1) = '/'),
    device text NOT NULL,
    inode text NOT NULL,
    marker uuid NOT NULL,
    trust_local_moves boolean NOT NULL DEFAULT false,
    generation bigint NOT NULL DEFAULT 0 CHECK (generation >= 0),
    availability text NOT NULL DEFAULT 'unknown'
        CHECK (availability IN ('unknown','online','offline')),
    reconciled_at timestamptz,
    configured_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (library_id, root_id)
);
CREATE INDEX library_roots_library ON library_roots (library_id, root_id);

CREATE TABLE catalog_items (
    item_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991),
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 512),
    title_key text COLLATE "C" NOT NULL,
    search_fields text[] NOT NULL,
    metadata jsonb NOT NULL,
    overrides jsonb NOT NULL DEFAULT '{}',
    availability text NOT NULL CHECK (availability IN ('available','processing','unavailable')),
    version_id uuid,
    cover_id uuid,
    UNIQUE (library_id, item_id)
);
CREATE INDEX catalog_title_page ON catalog_items (title_key, item_id);
CREATE INDEX catalog_library_page ON catalog_items (library_id, title_key, item_id);

CREATE TABLE named_entities (
    entity_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    kind text NOT NULL CHECK (kind IN ('authors','narrators','series')),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 256),
    UNIQUE (kind, name)
);
CREATE TABLE item_entities (
    item_id uuid NOT NULL REFERENCES catalog_items,
    entity_id uuid NOT NULL REFERENCES named_entities,
    PRIMARY KEY (item_id, entity_id)
);
CREATE INDEX item_entities_entity ON item_entities (entity_id, item_id);

CREATE TABLE media_versions (
    version_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    item_id uuid NOT NULL REFERENCES catalog_items,
    signature bytea NOT NULL CHECK (octet_length(signature) = 32),
    duration_ms bigint NOT NULL CHECK (duration_ms BETWEEN 1 AND 9007199254740991),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (item_id, signature),
    UNIQUE (item_id, version_id)
);
ALTER TABLE catalog_items ADD FOREIGN KEY (item_id, version_id)
    REFERENCES media_versions (item_id, version_id);

CREATE TABLE media_contents (
    sha256 bytea NOT NULL CHECK (octet_length(sha256) = 32),
    size_bytes bigint NOT NULL CHECK (size_bytes >= 0),
    PRIMARY KEY (sha256, size_bytes)
);
CREATE TABLE media_tracks (
    track_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    version_id uuid NOT NULL REFERENCES media_versions,
    ordinal integer NOT NULL CHECK (ordinal > 0),
    offset_ms bigint NOT NULL CHECK (offset_ms >= 0),
    duration_ms bigint NOT NULL CHECK (duration_ms > 0 AND offset_ms + duration_ms <= 9007199254740991),
    label text,
    stream_index integer NOT NULL CHECK (stream_index >= 0),
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    FOREIGN KEY (sha256, size_bytes) REFERENCES media_contents,
    UNIQUE (version_id, ordinal)
);
CREATE TABLE media_chapters (
    chapter_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    version_id uuid NOT NULL REFERENCES media_versions,
    title text NOT NULL,
    start_ms bigint NOT NULL CHECK (start_ms >= 0),
    end_ms bigint NOT NULL CHECK (end_ms > start_ms AND end_ms <= 9007199254740991)
);
CREATE INDEX media_chapters_timeline ON media_chapters (version_id, start_ms, chapter_id);

CREATE TABLE media_covers (
    cover_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    version_id uuid NOT NULL REFERENCES media_versions,
    sha256 bytea NOT NULL CHECK (octet_length(sha256) = 32),
    size_bytes integer NOT NULL CHECK (size_bytes > 0),
    extension text NOT NULL CHECK (extension IN ('jpg','png')),
    UNIQUE (version_id, sha256, size_bytes),
    UNIQUE (version_id, cover_id)
);
ALTER TABLE catalog_items ADD FOREIGN KEY (version_id, cover_id)
    REFERENCES media_covers (version_id, cover_id);
ALTER TABLE catalog_items ADD CHECK (cover_id IS NULL OR version_id IS NOT NULL);

CREATE TABLE scan_locations (
    location_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL,
    root_id uuid NOT NULL,
    relative_path text NOT NULL,
    item_id uuid NOT NULL,
    version_id uuid,
    move_identity bytea,
    files jsonb NOT NULL CHECK (jsonb_typeof(files) = 'array'),
    state text NOT NULL CHECK (state IN ('available','missing','pending','invalid')),
    diagnostic text,
    FOREIGN KEY (library_id, root_id) REFERENCES library_roots (library_id, root_id),
    FOREIGN KEY (library_id, item_id) REFERENCES catalog_items (library_id, item_id),
    FOREIGN KEY (item_id, version_id) REFERENCES media_versions (item_id, version_id),
    UNIQUE (root_id, relative_path),
    UNIQUE (item_id)
);
CREATE INDEX scan_locations_move ON scan_locations (root_id, move_identity) WHERE move_identity IS NOT NULL;
CREATE TABLE scan_location_history (
    history_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    location_id uuid NOT NULL REFERENCES scan_locations,
    generation bigint NOT NULL CHECK (generation > 0),
    relative_path text NOT NULL,
    version_id uuid REFERENCES media_versions,
    files jsonb NOT NULL,
    state text NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX scan_location_history_lookup ON scan_location_history (location_id, generation);

CREATE TABLE scan_file_cache (
    root_id uuid NOT NULL REFERENCES library_roots,
    fingerprint text NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    probe jsonb NOT NULL,
    PRIMARY KEY (root_id, fingerprint),
    FOREIGN KEY (sha256, size_bytes) REFERENCES media_contents
);

CREATE TABLE scan_jobs (
    job_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries,
    mode text NOT NULL CHECK (mode IN ('full','incremental')),
    state text NOT NULL DEFAULT 'queued'
        CHECK (state IN ('queued','running','succeeded','failed','cancel_requested','cancelled')),
    processed bigint NOT NULL DEFAULT 0 CHECK (processed >= 0),
    total bigint CHECK (total >= processed),
    generation bigint NOT NULL DEFAULT 0 CHECK (generation >= 0),
    available_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    ended_at timestamptz,
    error_code text,
    retry_of_job_id uuid REFERENCES scan_jobs,
    enumerated bigint NOT NULL DEFAULT 0,
    cache_hits bigint NOT NULL DEFAULT 0,
    probe_calls bigint NOT NULL DEFAULT 0,
    catalog_writes bigint NOT NULL DEFAULT 0,
    coverage jsonb NOT NULL DEFAULT '{}'
);
CREATE INDEX scan_jobs_page ON scan_jobs (available_at DESC, job_id DESC);
CREATE INDEX scan_jobs_library_page ON scan_jobs (library_id, available_at DESC, job_id DESC);
CREATE INDEX scan_jobs_queue ON scan_jobs (available_at, job_id) WHERE state = 'queued';
CREATE UNIQUE INDEX scan_jobs_library_active ON scan_jobs (library_id)
    WHERE state IN ('running','cancel_requested');

CREATE TABLE scan_runs (
    job_id uuid NOT NULL REFERENCES scan_jobs,
    root_id uuid NOT NULL REFERENCES library_roots,
    generation bigint NOT NULL CHECK (generation > 0),
    state text NOT NULL CHECK (state IN ('enumerating','complete','offline','interrupted')),
    PRIMARY KEY (job_id, root_id),
    UNIQUE (root_id, generation)
);

CREATE TABLE scan_workers (
    worker_id uuid PRIMARY KEY,
    claiming_until timestamptz NOT NULL
);

CREATE TABLE catalog_receipts (
    user_id uuid NOT NULL REFERENCES users,
    device_id uuid NOT NULL REFERENCES devices,
    operation text NOT NULL,
    target text NOT NULL,
    key text NOT NULL,
    request_sha256 bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
    response jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, device_id, operation, target, key)
);

CREATE TABLE user_shelf (
    user_id uuid NOT NULL REFERENCES users,
    item_id uuid NOT NULL REFERENCES catalog_items,
    added_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, item_id)
);
CREATE INDEX user_shelf_page ON user_shelf (user_id, added_at DESC, item_id DESC);
-- migration: 0005_scan_location_claims
-- A displaced missing location retains its actual path and item history.
ALTER TABLE scan_locations
    ADD COLUMN path_claimed boolean NOT NULL DEFAULT true,
    ADD CONSTRAINT scan_locations_unclaimed_missing CHECK (path_claimed OR state = 'missing'),
    DROP CONSTRAINT scan_locations_root_id_relative_path_key;

CREATE UNIQUE INDEX scan_locations_claimed_path ON scan_locations (root_id, relative_path)
    WHERE path_claimed;
-- migration: 0006_scan_file_diagnostics
-- A deferred or rejected source can have a scan result before it has a book identity.
ALTER TABLE scan_runs ADD COLUMN file_diagnostics jsonb NOT NULL DEFAULT '{}'
    CHECK (jsonb_typeof(file_diagnostics) = 'object');
-- migration: 0007_scan_source_file_keys
-- Physical membership of the current location, independent of track order.
ALTER TABLE scan_locations ADD COLUMN source_file_keys jsonb
    CHECK (jsonb_typeof(source_file_keys) = 'array'
           AND source_file_keys <> '[]'::jsonb);
-- migration: 0008_direct_playback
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
-- migration: 0009_scan_execution
-- Upgrade only after the v8 API/worker fleet has stopped and its probe trees drained.
DO $$
BEGIN
    IF EXISTS (SELECT FROM scan_jobs WHERE state IN ('running','cancel_requested'))
       AND current_setting('ab.scan_v8_drained', true) IS DISTINCT FROM 'on' THEN
        RAISE EXCEPTION 'Stop v8 services and verify probe trees have exited before setting ab.scan_v8_drained=on';
    END IF;
END $$;

ALTER TABLE scan_jobs
    DROP CONSTRAINT scan_jobs_state_check,
    ADD CONSTRAINT scan_jobs_state_check CHECK (
        state IN ('queued','running','retry_wait','succeeded','failed','cancel_requested','cancelled')
    ),
    ADD COLUMN kind text NOT NULL DEFAULT 'scan' CHECK (kind='scan'),
    ADD COLUMN parameters_sha256 bytea GENERATED ALWAYS AS
        (sha256(('scan:' || library_id::text || ':' || mode)::bytea)) STORED,
    ADD COLUMN priority smallint NOT NULL DEFAULT 50 CHECK (priority BETWEEN 0 AND 100),
    ADD COLUMN max_attempts smallint NOT NULL DEFAULT 3 CHECK (max_attempts BETWEEN 1 AND 10),
    ADD COLUMN submitted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    ADD COLUMN worker_id uuid,
    ADD COLUMN slot smallint CHECK (slot BETWEEN 1 AND 32),
    ADD COLUMN lease_until timestamptz,
    ADD COLUMN heartbeat_at timestamptz,
    ADD COLUMN result jsonb;
UPDATE scan_jobs SET submitted_at=available_at;

CREATE TABLE scan_attempts (
    job_id uuid NOT NULL REFERENCES scan_jobs,
    generation bigint NOT NULL CHECK (generation > 0),
    worker_id uuid,
    slot smallint CHECK (slot BETWEEN 1 AND 32),
    ready_at timestamptz NOT NULL,
    started_at timestamptz NOT NULL,
    heartbeat_at timestamptz,
    lease_until timestamptz,
    ended_at timestamptz,
    outcome text CHECK (outcome IN ('succeeded','failed','expired','cancelled')),
    error_code text,
    recovery_reason text,
    reaped_at timestamptz,
    reap_evidence text CHECK (reap_evidence IN ('slot_released','v8_operator_drain')),
    counts jsonb,
    PRIMARY KEY (job_id,generation),
    CHECK ((outcome IS NULL) = (ended_at IS NULL)),
    CHECK ((reaped_at IS NULL) = (reap_evidence IS NULL))
);

INSERT INTO scan_attempts(job_id,generation,ready_at,started_at,ended_at,outcome,error_code,
                          recovery_reason,reaped_at,reap_evidence,counts)
SELECT job_id,generation,available_at,coalesce(started_at,available_at),
       coalesce(ended_at,clock_timestamp()),
       CASE state WHEN 'running' THEN 'expired' WHEN 'cancel_requested' THEN 'cancelled'
                  ELSE state END,
       CASE state WHEN 'running' THEN 'V8_EXECUTION_INTERRUPTED' ELSE error_code END,
       CASE WHEN state IN ('running','cancel_requested') THEN 'v8_operator_drain' ELSE 'v8_history' END,
       CASE WHEN state IN ('running','cancel_requested') THEN clock_timestamp() END,
       CASE WHEN state IN ('running','cancel_requested') THEN 'v8_operator_drain' END,
       jsonb_build_object('enumerated',enumerated,'processed',processed,'cache_hits',cache_hits,
                          'probe_calls',probe_calls,'catalog_writes',catalog_writes)
FROM scan_jobs WHERE generation > 0;
UPDATE scan_runs SET state='interrupted' WHERE state='enumerating';
UPDATE scan_jobs SET state='retry_wait',error_code='V8_EXECUTION_INTERRUPTED',
    available_at=clock_timestamp(),ended_at=NULL
WHERE state='running';
UPDATE scan_jobs SET state='cancelled',ended_at=clock_timestamp()
WHERE state='cancel_requested';
UPDATE scan_jobs SET result=jsonb_build_object('coverage',coverage,'processed',processed)
WHERE state='succeeded';
DELETE FROM scan_workers;
ALTER TABLE scan_jobs ADD CONSTRAINT scan_jobs_execution CHECK (
    (state IN ('running','cancel_requested') AND worker_id IS NOT NULL AND slot IS NOT NULL
        AND lease_until IS NOT NULL AND heartbeat_at IS NOT NULL)
    OR
    (state NOT IN ('running','cancel_requested') AND worker_id IS NULL AND slot IS NULL
        AND lease_until IS NULL AND heartbeat_at IS NULL)
);

ALTER TABLE scan_runs ADD COLUMN execution_generation bigint;
UPDATE scan_runs r SET execution_generation=j.generation FROM scan_jobs j WHERE r.job_id=j.job_id;
ALTER TABLE scan_runs
    ALTER COLUMN execution_generation SET NOT NULL,
    DROP CONSTRAINT scan_runs_pkey,
    ADD PRIMARY KEY (job_id,execution_generation,root_id),
    ADD FOREIGN KEY (job_id,execution_generation) REFERENCES scan_attempts;

DROP INDEX scan_jobs_page;
DROP INDEX scan_jobs_library_page;
DROP INDEX scan_jobs_queue;
CREATE INDEX scan_jobs_page ON scan_jobs (submitted_at DESC,job_id DESC);
CREATE INDEX scan_jobs_library_page ON scan_jobs (library_id,submitted_at DESC,job_id DESC);
CREATE INDEX scan_jobs_queue ON scan_jobs (priority DESC,available_at,job_id)
    WHERE state IN ('queued','retry_wait');
CREATE INDEX scan_jobs_expiry ON scan_jobs (lease_until,job_id) WHERE slot IS NOT NULL;
CREATE UNIQUE INDEX scan_jobs_slot ON scan_jobs (slot) WHERE slot IS NOT NULL;

CREATE TABLE scan_limits (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    active_slots smallint NOT NULL DEFAULT 2 CHECK (active_slots BETWEEN 1 AND 32),
    storage_id uuid,
    delayed_retries integer NOT NULL DEFAULT 64 CHECK (delayed_retries BETWEEN 0 AND 1000)
);
INSERT INTO scan_limits DEFAULT VALUES;
-- migration: 0010_scan_object_claims
-- An object can be installed before a complete book has any media rows.
CREATE TABLE scan_object_claims (
    kind text NOT NULL CHECK (kind IN ('track','jpg','png')),
    sha256 bytea NOT NULL CHECK (octet_length(sha256)=32),
    size_bytes bigint NOT NULL CHECK (size_bytes>0),
    job_id uuid NOT NULL,
    generation bigint NOT NULL,
    PRIMARY KEY (kind,sha256,size_bytes,job_id,generation),
    FOREIGN KEY (job_id,generation) REFERENCES scan_attempts
);

-- Both checks include every historical version, including bytes held by an old session.
CREATE INDEX media_tracks_object ON media_tracks (sha256,size_bytes);
CREATE INDEX media_covers_object ON media_covers (sha256,size_bytes,extension);
-- migration: 0011_split_playback_progress
-- Progress batches and playback commands hold different rows through WAL commit.
CREATE TABLE playback_branch_progress (
    session_id uuid PRIMARY KEY REFERENCES playback_sessions,
    base_revision bigint NOT NULL,
    last_position jsonb NOT NULL,
    next_sequence bigint NOT NULL DEFAULT 1,
    conflict_id uuid
);

INSERT INTO playback_branch_progress (session_id,base_revision,last_position,next_sequence,conflict_id)
SELECT session_id,base_revision,last_position,next_sequence,conflict_id FROM playback_sessions;

ALTER TABLE playback_sessions
    DROP COLUMN base_revision,
    DROP COLUMN last_position,
    DROP COLUMN next_sequence,
    DROP COLUMN conflict_id;
-- migration: 0012_derived_playback
-- Existing scan jobs, session targets, and receipts retain their original identities.
ALTER TABLE scan_jobs
    ALTER COLUMN library_id DROP NOT NULL,
    DROP CONSTRAINT scan_jobs_kind_check,
    DROP CONSTRAINT scan_jobs_mode_check,
    DROP CONSTRAINT scan_jobs_slot_check,
    DROP COLUMN parameters_sha256,
    ADD COLUMN version_id uuid REFERENCES media_versions,
    ADD COLUMN generation_spec jsonb,
    ADD COLUMN result_artifact_ids uuid[] NOT NULL DEFAULT '{}',
    ADD CONSTRAINT job_kind_parameters CHECK (
        (kind='scan' AND mode IN ('full','incremental') AND library_id IS NOT NULL
            AND version_id IS NULL AND generation_spec IS NULL)
        OR (kind IN ('prebuild','on_demand') AND mode IN ('mp4','hls') AND library_id IS NOT NULL
            AND version_id IS NOT NULL AND generation_spec IS NOT NULL AND jsonb_typeof(generation_spec)='object')
        OR (kind='cleanup' AND mode IN ('derived_cache','orphan_attempts') AND library_id IS NULL
            AND version_id IS NULL AND generation_spec IS NULL)),
    ADD CONSTRAINT job_lane_slot CHECK (slot IS NULL OR
        (kind='scan' AND slot BETWEEN 1 AND 32) OR
        (kind='on_demand' AND slot BETWEEN 33 AND 64) OR
        (kind IN ('prebuild','cleanup') AND slot BETWEEN 65 AND 96));
ALTER TABLE scan_jobs ADD COLUMN parameters_sha256 bytea GENERATED ALWAYS AS (
    sha256(CASE kind
        WHEN 'scan' THEN ('scan:' || library_id::text || ':' || mode)::bytea
        WHEN 'cleanup' THEN ('cleanup:' || mode)::bytea
        ELSE ('derived:' || generation_spec::text)::bytea
    END)
) STORED;
ALTER TABLE scan_attempts DROP CONSTRAINT scan_attempts_slot_check,
    ADD CONSTRAINT attempt_slot CHECK (slot BETWEEN 1 AND 96);
DROP INDEX scan_jobs_library_active;
CREATE UNIQUE INDEX scan_jobs_library_active ON scan_jobs(library_id)
    WHERE kind='scan' AND state IN ('running','cancel_requested');
CREATE INDEX derived_jobs_queue ON scan_jobs(kind,priority DESC,available_at,job_id)
    WHERE kind<>'scan' AND state IN ('queued','retry_wait');

CREATE TABLE derived_outputs (
    job_id uuid PRIMARY KEY REFERENCES scan_jobs,
    cache_key bytea NOT NULL CHECK (octet_length(cache_key)=32),
    snapshot_id uuid,
    coverage_ms bigint NOT NULL DEFAULT 0 CHECK (coverage_ms>=0),
    used_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    detached boolean NOT NULL DEFAULT false,
    retired_at timestamptz
);
CREATE UNIQUE INDEX derived_active_key ON derived_outputs(cache_key) WHERE retired_at IS NULL AND NOT detached;
CREATE INDEX derived_output_age ON derived_outputs(used_at,job_id) WHERE retired_at IS NULL;

CREATE TABLE derived_files (
    file_id uuid PRIMARY KEY,
    job_id uuid NOT NULL REFERENCES derived_outputs ON DELETE CASCADE,
    generation bigint NOT NULL,
    kind text NOT NULL CHECK (kind IN ('artifacts','manifests','segments')),
    track_id uuid REFERENCES media_tracks,
    origin_ms bigint NOT NULL DEFAULT 0 CHECK (origin_ms>=0),
    sha256 bytea NOT NULL CHECK (octet_length(sha256)=32),
    size_bytes bigint NOT NULL CHECK (size_bytes>0),
    superseded_at timestamptz,
    CHECK ((kind='artifacts')=(track_id IS NOT NULL)),
    FOREIGN KEY(job_id,generation) REFERENCES scan_attempts
);
CREATE INDEX derived_files_by_job ON derived_files(job_id,kind,origin_ms);
CREATE INDEX derived_files_superseded ON derived_files(superseded_at) WHERE superseded_at IS NOT NULL;
ALTER TABLE derived_outputs ADD CONSTRAINT derived_snapshot
    FOREIGN KEY(snapshot_id) REFERENCES derived_files DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE derived_staging (
    job_id uuid NOT NULL,
    generation bigint NOT NULL,
    reserved_bytes bigint NOT NULL CHECK (reserved_bytes>0),
    reserved_files integer NOT NULL CHECK (reserved_files>0),
    PRIMARY KEY (job_id,generation),
    FOREIGN KEY(job_id,generation) REFERENCES scan_attempts
);

ALTER TABLE playback_sessions
    ADD COLUMN playback_mode text NOT NULL DEFAULT 'direct' CHECK (playback_mode IN ('direct','remux','transcode')),
    ADD COLUMN playback_hls boolean NOT NULL DEFAULT false,
    ADD COLUMN playback_mp4 boolean NOT NULL DEFAULT true,
    ADD COLUMN target_job_id uuid REFERENCES derived_outputs ON DELETE SET NULL,
    ADD CONSTRAINT derived_session_target CHECK (target_job_id IS NULL OR target_id IS NOT NULL);
CREATE INDEX playback_derived_refs ON playback_sessions(target_job_id,active_until)
    WHERE NOT closed AND target_job_id IS NOT NULL;

CREATE OR REPLACE FUNCTION close_revoked_playback_device() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE playback_sessions
        SET closed=true, target_id=NULL, target_position=NULL, target_job_id=NULL
        WHERE device_id=NEW.device_id AND NOT closed;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION close_revoked_playback_library() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE playback_sessions s
        SET closed=true, target_id=NULL, target_position=NULL, target_job_id=NULL
        FROM catalog_items i WHERE s.item_id=i.item_id AND NOT s.closed
          AND s.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    RETURN OLD;
END $$;

CREATE TABLE derived_usage (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    published_bytes bigint NOT NULL DEFAULT 0 CHECK (published_bytes>=0),
    published_files bigint NOT NULL DEFAULT 0 CHECK (published_files>=0),
    staged_bytes bigint NOT NULL DEFAULT 0 CHECK (staged_bytes>=0),
    staged_files bigint NOT NULL DEFAULT 0 CHECK (staged_files>=0)
);
INSERT INTO derived_usage DEFAULT VALUES;

CREATE FUNCTION account_derived_storage() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_TABLE_NAME='derived_files' THEN
        IF TG_OP='INSERT' THEN
            UPDATE derived_usage SET published_bytes=published_bytes+NEW.size_bytes,
                published_files=published_files+1;
        ELSE
            UPDATE derived_usage SET published_bytes=published_bytes-OLD.size_bytes,
                published_files=published_files-1;
        END IF;
    ELSE
        IF TG_OP='INSERT' THEN
            UPDATE derived_usage SET staged_bytes=staged_bytes+NEW.reserved_bytes,
                staged_files=staged_files+NEW.reserved_files;
        ELSE
            UPDATE derived_usage SET staged_bytes=staged_bytes-OLD.reserved_bytes,
                staged_files=staged_files-OLD.reserved_files;
        END IF;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER derived_file_usage AFTER INSERT OR DELETE ON derived_files
FOR EACH ROW EXECUTE FUNCTION account_derived_storage();
CREATE TRIGGER derived_staging_usage AFTER INSERT OR DELETE ON derived_staging
FOR EACH ROW EXECUTE FUNCTION account_derived_storage();
-- migration: 0013_verified_media_outputs
-- Keep existing job identities and receipts. Hash parameter text as UTF-8
-- rather than passing it through the bytea escape parser.
ALTER TABLE scan_jobs ALTER COLUMN parameters_sha256 DROP EXPRESSION;
ALTER TABLE scan_jobs ALTER COLUMN parameters_sha256 SET NOT NULL;

CREATE FUNCTION digest_job_parameters() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    NEW.parameters_sha256 := sha256(convert_to(CASE NEW.kind
        WHEN 'scan' THEN 'scan:' || NEW.library_id::text || ':' || NEW.mode
        WHEN 'cleanup' THEN 'cleanup:' || NEW.mode
        ELSE 'derived:' || NEW.generation_spec::text
    END, 'UTF8'));
    RETURN NEW;
END $$;

CREATE TRIGGER scan_jobs_parameters_digest
BEFORE INSERT OR UPDATE OF kind,library_id,mode,generation_spec ON scan_jobs
FOR EACH ROW EXECUTE FUNCTION digest_job_parameters();

-- Some v12 descriptions with backslashes were accepted but hashed after
-- escape decoding. Recalculate their digests from the original JSON.
UPDATE scan_jobs SET generation_spec=generation_spec WHERE generation_spec IS NOT NULL;

-- v12 did not decode HLS segments before publication. Withdraw those old
-- representations. Normal retention handles the already-installed files.
WITH retired AS (
    UPDATE derived_outputs o SET retired_at=clock_timestamp()
    FROM scan_jobs j WHERE j.job_id=o.job_id AND j.mode='hls'
        AND o.snapshot_id IS NOT NULL AND o.retired_at IS NULL
    RETURNING o.job_id
)
UPDATE scan_jobs j SET state='cancel_requested'
FROM retired WHERE j.job_id=retired.job_id AND j.state='running';
-- migration: 0014_offline_sync
ALTER TABLE playback_branch_progress ADD COLUMN branch_mode text NOT NULL DEFAULT 'progress'
    CHECK (branch_mode IN ('progress', 'history_only'));

-- Legacy receipts contain the exact time used for history in the same commit.
ALTER TABLE playback_conflicts ADD COLUMN committed_at timestamptz;
UPDATE playback_conflicts c SET committed_at=(b.response->>'committed_at')::timestamptz
FROM playback_batches b WHERE (b.user_id,b.batch_id)=(c.user_id,c.batch_id);
ALTER TABLE playback_conflicts ALTER COLUMN committed_at SET NOT NULL;
CREATE INDEX playback_conflicts_page ON playback_conflicts (user_id, committed_at DESC, conflict_id DESC);

-- Earlier non-listen events stored only the content digest. Their positions
-- cannot be reconstructed, but all new events retain the original coordinate.
ALTER TABLE playback_events ADD COLUMN position jsonb;
UPDATE playback_events SET position=entry->'position' WHERE entry IS NOT NULL;

CREATE INDEX scan_jobs_download_archives ON scan_jobs (version_id, ended_at DESC, job_id DESC)
    WHERE mode='mp4' AND state='succeeded';
-- migration: 0015_account_operations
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
-- migration: 0016_account_transfer_and_export_pages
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
-- migration: 0017_listening_catalog
CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;
CREATE COLLATION discovery_characters (provider = icu, locale = 'und', deterministic = true);

-- Existing case-folded fields remain the source of the legacy literal query.
CREATE FUNCTION discovery_text(input text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT btrim(regexp_replace(normalize(input, NFKC) COLLATE discovery_characters, '[^[:alnum:]]+', ' ', 'g'))
$$;

CREATE FUNCTION discovery_document(fields text[]) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT string_agg(discovery_text(field), E'\n' ORDER BY ord)
    FROM unnest(fields) WITH ORDINALITY AS f(field, ord)
$$;

CREATE FUNCTION discovery_short_terms(document text) RETURNS text[]
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT ARRAY(
        SELECT DISTINCT substr(word, at, size) COLLATE "C"
        FROM regexp_split_to_table(document, '[[:space:]]+') AS word
        CROSS JOIN LATERAL generate_series(1, char_length(word)) AS at
        CROSS JOIN generate_series(1, 2) AS size
        WHERE at + size - 1 <= char_length(word)
        ORDER BY 1
    )
$$;

CREATE FUNCTION discovery_title(input text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT coalesce(string_agg(
        CASE WHEN part[1] IS NULL THEN part[2]
             ELSE '0' || lpad(length(number)::text, 3, '0') || number END, '' ORDER BY ord), '')
    FROM regexp_matches(left(discovery_text(input),512), '([0-9]+)|([^0-9]+)', 'g')
        WITH ORDINALITY AS parts(part, ord)
    CROSS JOIN LATERAL (VALUES (coalesce(nullif(ltrim(part[1], '0'), ''), '0'))) AS digits(number)
$$;

ALTER TABLE catalog_items
    ADD COLUMN discovery_document text COLLATE "C"
        GENERATED ALWAYS AS (discovery_document(search_fields)) STORED,
    ADD COLUMN discovery_title text COLLATE "C"
        GENERATED ALWAYS AS (discovery_title(title_key)) STORED,
    ADD COLUMN work_id uuid NOT NULL DEFAULT gen_random_uuid();
CREATE INDEX catalog_discovery_terms ON catalog_items USING gin (discovery_short_terms(discovery_document))
    WHERE NOT hidden;
CREATE INDEX catalog_discovery_text ON catalog_items USING gin (discovery_document gin_trgm_ops)
    WHERE NOT hidden;
CREATE INDEX catalog_discovery_order ON catalog_items (discovery_title,item_id) WHERE NOT hidden;
CREATE INDEX catalog_discovery_library ON catalog_items (library_id,discovery_title,item_id) WHERE NOT hidden;
CREATE INDEX catalog_work ON catalog_items (work_id) WHERE NOT hidden;

ALTER TABLE item_entities ADD COLUMN volume integer CHECK (volume BETWEEN 1 AND 1000000);
CREATE INDEX catalog_series_volume ON item_entities (entity_id,volume,item_id) WHERE volume IS NOT NULL;

ALTER TABLE user_progress ADD COLUMN last_confirmed_at timestamptz;
UPDATE user_progress p SET last_confirmed_at = (
    SELECT max(committed_at) FROM playback_events e
    WHERE e.user_id=p.user_id AND e.item_id=p.item_id AND e.entry IS NOT NULL
) WHERE p.position IS NOT NULL;
CREATE INDEX user_progress_recent ON user_progress (user_id,last_confirmed_at DESC NULLS LAST,item_id)
    WHERE position IS NOT NULL;

CREATE FUNCTION stamp_confirmed_progress() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    NEW.last_confirmed_at = statement_timestamp();
    RETURN NEW;
END $$;
CREATE TRIGGER progress_confirmation BEFORE INSERT OR UPDATE OF position ON user_progress
FOR EACH ROW WHEN (NEW.position IS NOT NULL) EXECUTE FUNCTION stamp_confirmed_progress();

CREATE TABLE user_collections (
    user_id uuid NOT NULL REFERENCES users,
    collection_id uuid NOT NULL,
    name text CHECK (char_length(btrim(name)) BETWEEN 1 AND 100),
    item_ids uuid[] NOT NULL CHECK (cardinality(item_ids) <= 100),
    revision bigint NOT NULL CHECK (revision BETWEEN 1 AND 9007199254740991),
    CHECK ((collection_id='00000000-0000-0000-0000-000000000000') = (name IS NULL)),
    PRIMARY KEY (user_id,collection_id)
);

CREATE FUNCTION erase_user_collections() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM user_collections WHERE user_id = NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION erase_user_collections() FROM PUBLIC;
CREATE TRIGGER account_collections_erasure AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (NEW.erased_at IS NOT NULL AND OLD.erased_at IS NULL)
EXECUTE FUNCTION erase_user_collections();
-- migration: 0018_operations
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
-- migration: 0019_operations_reconciliation
-- A targeted scan can repair a source whose media revision changes during the scan.
-- Keep the revision it was asked to repair. Historical jobs have no such snapshot.
ALTER TABLE scan_jobs ADD COLUMN target_version_id uuid
    CHECK (target_version_id IS NULL OR target_item_id IS NOT NULL);

ALTER TABLE scan_runs ADD COLUMN walked_entries integer NOT NULL DEFAULT 0 CHECK (walked_entries >= 0),
    ADD COLUMN inventory_slices integer NOT NULL DEFAULT 0 CHECK (inventory_slices >= 0);
-- migration: 0020_resumable_scan_inventory
ALTER TABLE library_roots ADD COLUMN scan_coverage text NOT NULL DEFAULT 'unknown'
    CHECK (scan_coverage IN ('unknown','complete','interrupted'));

-- v19 recorded any interrupted traversal as offline. Restore the last
-- observed reachability where older full-run evidence supports that value.
WITH latest AS (
    SELECT DISTINCT ON (r.root_id) r.root_id,r.state
    FROM scan_runs r JOIN scan_jobs j USING(job_id)
    WHERE j.target_item_id IS NULL AND r.state <> 'enumerating'
    ORDER BY r.root_id,r.generation DESC
)
UPDATE library_roots r SET scan_coverage=CASE WHEN l.state='complete' THEN 'complete' ELSE 'interrupted' END,
    availability=CASE WHEN l.state='interrupted' AND r.availability='offline' THEN coalesce((
        SELECT CASE WHEN history.state='complete' THEN 'online' ELSE 'offline' END
        FROM scan_runs history JOIN scan_jobs j USING(job_id)
        WHERE history.root_id=r.root_id AND j.target_item_id IS NULL AND history.state IN ('complete','offline')
        ORDER BY history.generation DESC LIMIT 1
    ),'unknown') ELSE r.availability END
FROM latest l WHERE r.root_id=l.root_id;

UPDATE libraries l SET availability=rollup.availability FROM (
   SELECT library_id,CASE WHEN bool_and(availability='online') THEN 'online'
       WHEN bool_and(availability='offline') THEN 'offline'
       WHEN bool_and(availability='unknown') THEN 'unknown' ELSE 'degraded' END AS availability
   FROM library_roots GROUP BY library_id
) rollup WHERE rollup.library_id=l.library_id AND rollup.availability<>l.availability;

CREATE TABLE scan_inventory_work (
    job_id uuid NOT NULL REFERENCES scan_jobs ON DELETE CASCADE,
    root_id uuid NOT NULL REFERENCES library_roots ON DELETE CASCADE,
    entries integer NOT NULL DEFAULT 0 CHECK (entries >= 0),
    slices integer NOT NULL DEFAULT 0 CHECK (slices >= 0),
    PRIMARY KEY (job_id,root_id)
);

CREATE TABLE scan_inventory_dirs (
    dir_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    parent_id bigint REFERENCES scan_inventory_dirs ON DELETE CASCADE,
    name text NOT NULL COLLATE "C",
    path text NOT NULL,
    depth smallint NOT NULL CHECK (depth BETWEEN 0 AND 48),
    stamp text,
    cursor bigint NOT NULL DEFAULT 0,
    entries integer NOT NULL DEFAULT 0 CHECK (entries >= 0),
    done boolean NOT NULL DEFAULT false,
    epoch integer NOT NULL DEFAULT 1,
    seen_epoch integer NOT NULL DEFAULT 0,
    FOREIGN KEY (job_id,root_id) REFERENCES scan_inventory_work ON DELETE CASCADE,
    UNIQUE (parent_id,name)
);
CREATE UNIQUE INDEX scan_inventory_root_dir ON scan_inventory_dirs(job_id,root_id) WHERE parent_id IS NULL;
CREATE INDEX scan_inventory_dirs_page ON scan_inventory_dirs(job_id,root_id,dir_id);
CREATE INDEX scan_inventory_dirs_pending ON scan_inventory_dirs(job_id,root_id,dir_id) WHERE NOT done;

CREATE TABLE scan_inventory_tracks (
    dir_id bigint NOT NULL REFERENCES scan_inventory_dirs ON DELETE CASCADE,
    name text NOT NULL COLLATE "C",
    PRIMARY KEY (dir_id,name)
);

CREATE TABLE scan_inventory_groups (
    group_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    group_path text NOT NULL,
    dir_id bigint NOT NULL REFERENCES scan_inventory_dirs ON DELETE CASCADE,
    leaf_name text,
    path_hash bytea NOT NULL,
    staged boolean NOT NULL DEFAULT false,
    move_identity bytea,
    origin_id uuid REFERENCES scan_locations,
    evidence jsonb,
    ordered_files jsonb,
    FOREIGN KEY (job_id,root_id) REFERENCES scan_inventory_work ON DELETE CASCADE,
    UNIQUE (job_id,root_id,path_hash)
);
CREATE INDEX scan_inventory_groups_page ON scan_inventory_groups(job_id,root_id,group_id);
CREATE INDEX scan_inventory_groups_dir ON scan_inventory_groups(dir_id);
CREATE INDEX scan_inventory_groups_moves ON scan_inventory_groups(job_id,root_id,move_identity) WHERE origin_id IS NOT NULL;

CREATE TABLE scan_run_files (
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    execution_generation bigint NOT NULL,
    path text NOT NULL,
    path_hash bytea NOT NULL,
    state text NOT NULL,
    code text NOT NULL,
    PRIMARY KEY (job_id,root_id,execution_generation,path_hash),
    FOREIGN KEY (job_id,root_id,execution_generation) REFERENCES scan_runs(job_id,root_id,execution_generation) ON DELETE CASCADE
);

ALTER TABLE scan_runs ADD COLUMN reused_entries integer NOT NULL DEFAULT 0 CHECK (reused_entries >= 0),
    ADD COLUMN enumeration_buffer_peak integer NOT NULL DEFAULT 0 CHECK (enumeration_buffer_peak >= 0);
-- migration: 0021_version_snapshot_faults
CREATE TABLE version_snapshot_faults (
    version_id uuid NOT NULL REFERENCES media_versions ON DELETE CASCADE,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    request_id uuid,
    error_code text NOT NULL CHECK (error_code IN ('MEDIA_UNAVAILABLE','MEDIA_GONE')),
    PRIMARY KEY (version_id,sha256,size_bytes),
    FOREIGN KEY (sha256,size_bytes) REFERENCES media_contents ON DELETE CASCADE
);

CREATE INDEX version_snapshot_faults_object ON version_snapshot_faults(sha256,size_bytes);
-- migration: 0022_snapshot_cache_key
-- An immutable content digest stays valid across repair, but earlier
-- clients may have cached damaged bytes under that digest's HTTP validator.
ALTER TABLE media_contents ADD COLUMN snapshot_cache_key uuid;
-- migration: 0023_snapshot_installation
-- Earlier workers did not distinguish a catalog reference from an installed
-- snapshot. Preserve the existing treatment of legacy rows (NULL).
ALTER TABLE media_contents ADD COLUMN snapshot_installed boolean;
ALTER TABLE media_contents ALTER COLUMN snapshot_installed SET DEFAULT false;
-- migration: 0024_snapshot_readiness
-- A repair could only rotate the validator after verifying the stored bytes.
UPDATE media_contents SET snapshot_installed=true
WHERE snapshot_installed IS NULL AND snapshot_cache_key IS NOT NULL;

-- A legacy path can be missing without proof that a copy was ever installed.
-- Fence that path until verification without recording a confirmed loss.
ALTER TABLE media_contents ADD COLUMN snapshot_recheck_required boolean NOT NULL DEFAULT false;

CREATE VIEW media_version_snapshot_states WITH (security_invoker=true) AS
SELECT v.version_id,
       CASE
         WHEN EXISTS (SELECT FROM media_tracks t JOIN version_snapshot_faults f USING(sha256,size_bytes)
                      WHERE t.version_id=v.version_id) THEN 'faulted'
         WHEN EXISTS (SELECT FROM media_tracks t JOIN media_contents c USING(sha256,size_bytes)
                      WHERE t.version_id=v.version_id AND c.snapshot_installed IS FALSE) THEN 'uninstalled'
         WHEN EXISTS (SELECT FROM media_tracks t JOIN media_contents c USING(sha256,size_bytes)
                      WHERE t.version_id=v.version_id AND c.snapshot_installed IS NULL) THEN 'unknown'
         ELSE 'installed'
       END AS state
FROM media_versions v;
-- migration: 0025_verified_snapshot_access
-- Old workers could record a loss against a catalog entry that had no
-- evidence of installation. Preserve those observations separately from
-- active faults. Verification can record a new fault if it finds damage.
CREATE TABLE legacy_snapshot_fault_history (
    LIKE version_snapshot_faults INCLUDING DEFAULTS INCLUDING CONSTRAINTS,
    archived_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (version_id,sha256,size_bytes)
);

WITH archived AS (
    DELETE FROM version_snapshot_faults f USING media_contents c
    WHERE f.sha256=c.sha256 AND f.size_bytes=c.size_bytes AND c.snapshot_installed IS DISTINCT FROM true
    RETURNING f.version_id,f.sha256,f.size_bytes,f.observed_at,f.request_id,f.error_code
)
INSERT INTO legacy_snapshot_fault_history(version_id,sha256,size_bytes,observed_at,request_id,error_code)
SELECT version_id,sha256,size_bytes,observed_at,request_id,error_code FROM archived;

-- A previous observation also warrants a fresh validator after repair.
UPDATE media_contents c SET snapshot_recheck_required=true
WHERE EXISTS (SELECT FROM legacy_snapshot_fault_history h
              WHERE h.sha256=c.sha256 AND h.size_bytes=c.size_bytes);

CREATE VIEW media_snapshot_access WITH (security_invoker=true) AS
SELECT c.sha256,c.size_bytes,c.snapshot_cache_key,
       (c.snapshot_installed IS DISTINCT FROM true OR c.snapshot_recheck_required OR EXISTS (
           SELECT FROM version_snapshot_faults f WHERE f.sha256=c.sha256 AND f.size_bytes=c.size_bytes
       )) AS snapshot_unavailable
FROM media_contents c;
-- migration: 0026_snapshot_fault_evidence
-- v25 archived ambiguous observations. The active rows left on that ledger
-- are backed by a verified installation or by an invalid file seen by v25.
-- Keep both forms of evidence even when installation history is still NULL.
ALTER TABLE version_snapshot_faults ADD COLUMN evidence text;

UPDATE version_snapshot_faults f
SET evidence=CASE WHEN c.snapshot_installed IS TRUE THEN 'verified_installation' ELSE 'invalid_snapshot' END
FROM media_contents c
WHERE (f.sha256,f.size_bytes)=(c.sha256,c.size_bytes);

ALTER TABLE version_snapshot_faults ALTER COLUMN evidence SET NOT NULL,
    ADD CONSTRAINT version_snapshot_fault_evidence CHECK (evidence IN ('verified_installation','invalid_snapshot'));
-- migration: 0027_archived_playback_receipts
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
-- migration: 0028_abs_import
ALTER TABLE catalog_items ADD COLUMN snapshot_only boolean NOT NULL DEFAULT false;

-- The import operator uses the migration role. API/worker cannot read source
-- identities, receipts or listening history. Worker sees only object GC keys.
CREATE TABLE abs_import_batches (
    batch_id uuid PRIMARY KEY,
    source_instance uuid NOT NULL,
    plan_sha256 bytea NOT NULL CHECK (octet_length(plan_sha256)=32),
    retry_of uuid REFERENCES abs_import_batches,
    state text NOT NULL CHECK (state IN ('running','interrupted','partial','complete')),
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    ended_at timestamptz
);

CREATE TABLE abs_import_libraries (
    source_instance uuid NOT NULL,
    source_library uuid NOT NULL,
    target_library uuid NOT NULL REFERENCES libraries,
    PRIMARY KEY (source_instance, source_library)
);

CREATE TABLE abs_import_users (
    source_instance uuid NOT NULL,
    source_user uuid NOT NULL,
    target_user uuid REFERENCES users,
    PRIMARY KEY (source_instance, source_user),
    UNIQUE (source_instance, target_user)
);

CREATE TABLE abs_import_items (
    source_instance uuid NOT NULL,
    source_item uuid NOT NULL,
    source_library uuid NOT NULL,
    source_media uuid NOT NULL,
    item_id uuid NOT NULL UNIQUE,
    first_version uuid NOT NULL,
    last_version uuid NOT NULL,
    last_folder uuid NOT NULL,
    last_source_path text NOT NULL,
    last_scan_ms bigint NOT NULL CHECK (last_scan_ms>0),
    last_fingerprint bytea NOT NULL CHECK (octet_length(last_fingerprint)=32),
    PRIMARY KEY (source_instance, source_item),
    FOREIGN KEY (source_instance, source_library) REFERENCES abs_import_libraries,
    FOREIGN KEY (item_id,first_version) REFERENCES media_versions(item_id,version_id),
    FOREIGN KEY (item_id,last_version) REFERENCES media_versions(item_id,version_id)
);

CREATE TABLE abs_import_versions (
    source_instance uuid NOT NULL,
    source_item uuid NOT NULL,
    source_version bytea NOT NULL CHECK (octet_length(source_version)=32),
    version_id uuid NOT NULL REFERENCES media_versions,
    tracks jsonb NOT NULL,
    PRIMARY KEY (source_instance,source_item,source_version),
    FOREIGN KEY (source_instance,source_item) REFERENCES abs_import_items
);

CREATE TABLE abs_import_locations (
    source_instance uuid NOT NULL,
    source_item uuid NOT NULL,
    batch_id uuid NOT NULL REFERENCES abs_import_batches,
    source_folder uuid NOT NULL,
    source_path text NOT NULL,
    track_paths jsonb NOT NULL,
    source_version bytea NOT NULL,
    PRIMARY KEY (source_instance,source_item,batch_id),
    FOREIGN KEY (source_instance,source_item,source_version) REFERENCES abs_import_versions
);

CREATE TABLE abs_import_listening (
    source_instance uuid NOT NULL,
    source_user uuid NOT NULL,
    source_item uuid NOT NULL,
    kind text NOT NULL CHECK (kind IN ('progress','bookmark','history')),
    source_key text NOT NULL,
    source_version uuid REFERENCES media_versions,
    source_record_id uuid,
    target_bookmark uuid,
    source_updated_ms bigint,
    source_book_ms bigint,
    listened_ms bigint CHECK (listened_ms>=0),
    result text NOT NULL CHECK (result IN ('imported','preserved')),
    PRIMARY KEY (source_instance,source_user,source_item,kind,source_key),
    FOREIGN KEY (source_instance,source_user) REFERENCES abs_import_users,
    FOREIGN KEY (source_instance,source_item) REFERENCES abs_import_items
);

CREATE FUNCTION erase_abs_import_listening() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    DELETE FROM abs_import_listening r USING abs_import_users u
      WHERE (r.source_instance,r.source_user)=(u.source_instance,u.source_user)
        AND u.target_user=NEW.user_id;
    UPDATE abs_import_users SET target_user=NULL WHERE target_user=NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION erase_abs_import_listening() FROM PUBLIC;
CREATE TRIGGER abs_import_account_erasure AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (NEW.erased_at IS NOT NULL AND OLD.erased_at IS NULL)
EXECUTE FUNCTION erase_abs_import_listening();

CREATE TABLE abs_import_results (
    batch_id uuid NOT NULL REFERENCES abs_import_batches,
    source_item uuid NOT NULL,
    outcome text NOT NULL CHECK (outcome IN ('added','updated','reused','skipped','conflict','failed')),
    reason text NOT NULL,
    listening_issues jsonb NOT NULL DEFAULT '[]',
    PRIMARY KEY (batch_id,source_item)
);

CREATE TABLE abs_import_pending_tracks (
    sha256 bytea NOT NULL CHECK (octet_length(sha256)=32),
    size_bytes bigint NOT NULL CHECK (size_bytes>0),
    active boolean NOT NULL,
    PRIMARY KEY (sha256,size_bytes)
);
-- migration: 0029_abs_import_preconditions
-- Persist the current ordered paths independently of the content version.
-- The latest compatible v28 observation seeds the pointer. Future updates
-- record it with the item's source state, independent of wall-clock order.
ALTER TABLE abs_import_items
    ADD COLUMN last_track_paths jsonb
        CHECK (jsonb_typeof(last_track_paths) = 'array'),
    ADD COLUMN metadata_revision bigint NOT NULL DEFAULT 1
        CHECK (metadata_revision > 0);

UPDATE abs_import_items i
SET last_track_paths = (
    SELECT l.track_paths
    FROM abs_import_locations l JOIN abs_import_batches b USING(batch_id)
    WHERE (l.source_instance,l.source_item,l.source_folder,l.source_path,l.source_version)
        = (i.source_instance,i.source_item,i.last_folder,i.last_source_path,i.last_fingerprint)
    ORDER BY b.started_at DESC,l.batch_id DESC
    LIMIT 1
);

ALTER TABLE abs_import_listening
    ADD COLUMN corrected_from_ms bigint
        CHECK (corrected_from_ms IS NULL OR
              (kind='bookmark' AND result='imported' AND corrected_from_ms>=0
               AND source_book_ms IS NOT NULL AND corrected_from_ms<>source_book_ms));

CREATE INDEX abs_import_bookmark_receipt
    ON abs_import_listening(target_bookmark) WHERE target_bookmark IS NOT NULL;
-- migration: 0030_download_groups
-- Earlier booleans did not distinguish an explicit assignment from inherited
-- registration or invitation permissions. All library groups start empty.
UPDATE site_rules SET default_download=false,version=version+1 WHERE default_download;
UPDATE invitations SET can_download=false WHERE can_download;
UPDATE library_grants SET can_download=false WHERE can_download;
DELETE FROM download_leases;

ALTER TABLE site_rules ADD CHECK (NOT default_download);
ALTER TABLE invitations ADD CHECK (NOT can_download);
ALTER TABLE library_grants ADD CHECK (NOT can_download);

CREATE TABLE library_downloaders (
    user_id uuid NOT NULL,
    library_id uuid NOT NULL,
    PRIMARY KEY (user_id, library_id),
    FOREIGN KEY (user_id, library_id) REFERENCES library_grants ON DELETE CASCADE
);

CREATE FUNCTION release_download_group() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM download_leases d USING media_versions v, catalog_items i
    WHERE d.version_id=v.version_id AND v.item_id=i.item_id
      AND d.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    RETURN NULL;
END $$;
CREATE TRIGGER release_download_group AFTER DELETE ON library_downloaders
FOR EACH ROW EXECUTE FUNCTION release_download_group();

CREATE OR REPLACE FUNCTION release_restricted_library() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='DELETE' OR NOT NEW.can_read OR NOT COALESCE(NEW.can_play,true) THEN
        UPDATE playback_sessions s SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
        FROM catalog_items i WHERE s.item_id=i.item_id AND NOT s.closed
          AND s.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    END IF;
    IF TG_OP='UPDATE' AND NOT NEW.can_read THEN
        DELETE FROM library_downloaders WHERE user_id=OLD.user_id AND library_id=OLD.library_id;
    END IF;
    RETURN NULL;
END $$;
DROP TRIGGER restricted_library ON library_grants;
CREATE TRIGGER restricted_library AFTER UPDATE OF can_read,can_play OR DELETE ON library_grants
FOR EACH ROW EXECUTE FUNCTION release_restricted_library();
-- migration: 0031_membership_expiry
ALTER TABLE invitations ADD COLUMN membership_days integer CHECK (membership_days BETWEEN 1 AND 3650);
ALTER TABLE users ADD COLUMN membership_expires_at timestamptz,
    ADD COLUMN points_balance bigint NOT NULL DEFAULT 0 CHECK (points_balance BETWEEN 0 AND 9007199254740991);
ALTER TABLE site_rules ADD COLUMN points_enabled boolean NOT NULL DEFAULT false,
    ADD COLUMN points_per_day integer NOT NULL DEFAULT 1 CHECK (points_per_day>0);

CREATE INDEX users_membership_expiry ON users(membership_expires_at, user_id)
    WHERE membership_expires_at IS NOT NULL AND NOT is_operator AND erased_at IS NULL;

CREATE TABLE membership_point_events (
    user_id uuid NOT NULL REFERENCES users,
    kind text NOT NULL,
    idempotency_key uuid NOT NULL,
    actor uuid NOT NULL REFERENCES users,
    delta bigint NOT NULL CHECK (delta BETWEEN -9007199254740991 AND 9007199254740991),
    balance_after bigint NOT NULL CHECK (balance_after BETWEEN 0 AND 9007199254740991),
    reason text CHECK (char_length(reason) BETWEEN 1 AND 200 AND btrim(reason)<>''),
    days integer CHECK (days BETWEEN 1 AND 3650),
    max_points bigint CHECK (max_points BETWEEN 1 AND 9007199254740991),
    membership_expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    PRIMARY KEY (user_id,kind,idempotency_key),
    CHECK (CASE kind
        WHEN 'adjust' THEN delta<>0 AND reason IS NOT NULL AND days IS NULL
            AND max_points IS NULL AND membership_expires_at IS NULL
        WHEN 'renew' THEN delta<0 AND reason IS NULL AND days IS NOT NULL
            AND max_points IS NOT NULL AND -delta<=max_points AND membership_expires_at IS NOT NULL
        WHEN 'extend' THEN delta=0 AND reason IS NULL AND days IS NOT NULL
            AND max_points IS NULL AND membership_expires_at IS NOT NULL
        ELSE false
    END)
);
CREATE INDEX membership_point_events_recent ON membership_point_events(user_id,created_at DESC,idempotency_key DESC);

-- Both closure paths hold the account row lock. Keep the existing tombstone
-- and erasure triggers so audit and shared catalogue identities remain valid.
CREATE FUNCTION erase_reader_account(subject uuid) RETURNS void
LANGUAGE plpgsql SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    UPDATE users SET disabled_at=COALESCE(disabled_at,clock_timestamp()),
        erased_at=clock_timestamp(),username='erased:'||gen_random_uuid(),
        password_hash='$argon2id$erased',preferences=DEFAULT,totp_key=NULL,totp_step=DEFAULT,
        membership_expires_at=NULL,points_balance=DEFAULT
        WHERE user_id=subject;
    DELETE FROM account_tokens WHERE user_id=subject;
    DELETE FROM membership_point_events WHERE user_id=subject;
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
    DELETE FROM download_transfers WHERE user_id=subject;
    DELETE FROM download_leases WHERE user_id=subject;
    DELETE FROM credential_families f USING devices d WHERE f.device_id=d.device_id AND d.user_id=subject;
    DELETE FROM devices WHERE user_id=subject;
    DELETE FROM library_grants WHERE user_id=subject;
END $$;
REVOKE ALL ON FUNCTION erase_reader_account(uuid) FROM PUBLIC;

CREATE OR REPLACE FUNCTION decide_account_closure(subject uuid, erase boolean) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    UPDATE users SET closure_decided_at=clock_timestamp()
      WHERE user_id=subject AND NOT is_operator AND erased_at IS NULL
        AND closure_requested_at IS NOT NULL AND closure_decided_at IS NULL;
    IF NOT FOUND THEN RETURN false; END IF;
    IF erase THEN PERFORM erase_reader_account(subject); END IF;
    RETURN true;
END $$;

CREATE FUNCTION expire_membership_account() RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    subject uuid;
BEGIN
    SELECT user_id INTO subject FROM users
      WHERE NOT is_operator AND erased_at IS NULL
        AND membership_expires_at <= statement_timestamp() - interval '168 hours'
      ORDER BY membership_expires_at,user_id LIMIT 1 FOR NO KEY UPDATE SKIP LOCKED;
    IF NOT FOUND THEN RETURN false; END IF;

    -- Read again under the same row lock used by renewal. An account whose
    -- extension committed before we acquired the lock is no longer eligible.
    UPDATE users SET closure_decided_at=clock_timestamp()
      WHERE user_id=subject AND NOT is_operator AND erased_at IS NULL
        AND membership_expires_at + interval '168 hours' <= clock_timestamp();
    IF NOT FOUND THEN RETURN false; END IF;
    PERFORM erase_reader_account(subject);
    INSERT INTO account_events(subject,action) VALUES(subject,'membership_account_erased');
    RETURN true;
END $$;
REVOKE ALL ON FUNCTION expire_membership_account() FROM PUBLIC;

CREATE OR REPLACE FUNCTION lock_catalog_batch_actor(actor_id uuid,library uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    PERFORM 1 FROM users WHERE user_id=actor_id AND disabled_at IS NULL AND erased_at IS NULL
        FOR NO KEY UPDATE;
    IF NOT FOUND THEN RETURN false; END IF;
    RETURN EXISTS (SELECT FROM users u JOIN library_grants g USING(user_id)
                  WHERE u.user_id=actor_id
                    AND (u.is_operator OR u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())
                    AND g.library_id=library AND COALESCE(g.can_edit,g.can_manage));
END $$;
-- migration: 0032_smtp_settings
CREATE TABLE smtp_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    enabled boolean NOT NULL DEFAULT false,
    from_address text NOT NULL DEFAULT '' CHECK (octet_length(from_address) <= 254),
    host text NOT NULL DEFAULT '' CHECK (octet_length(host) <= 253),
    port integer NOT NULL DEFAULT 465 CHECK (port BETWEEN 1 AND 65535),
    security text NOT NULL DEFAULT 'tls' CHECK (security IN ('tls', 'starttls')),
    auth boolean NOT NULL DEFAULT true,
    username text NOT NULL DEFAULT '' CHECK (octet_length(username) <= 512),
    password_ciphertext bytea CHECK (octet_length(password_ciphertext) BETWEEN 29 AND 1052),
    test_after timestamptz NOT NULL DEFAULT '-infinity',
    CHECK (NOT enabled OR (from_address <> '' AND host <> '' AND (NOT auth OR password_ciphertext IS NOT NULL)))
);

INSERT INTO smtp_settings DEFAULT VALUES;
-- migration: 0033_reader_email
CREATE TABLE reader_email (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    email text CHECK (octet_length(email) BETWEEN 1 AND 254),
    binding_id uuid,
    enabled boolean NOT NULL DEFAULT false,
    pending_email text CHECK (octet_length(pending_email) BETWEEN 1 AND 254),
    challenge_id uuid,
    challenge_hash bytea CHECK (octet_length(challenge_hash)=32),
    challenge_expires_at timestamptz,
    guesses integer NOT NULL DEFAULT 0 CHECK (guesses BETWEEN 0 AND 5),
    resend_after timestamptz NOT NULL DEFAULT '-infinity',
    welcome_until timestamptz,
    CHECK ((email IS NULL)=(binding_id IS NULL)),
    CHECK ((pending_email IS NULL)=(challenge_id IS NULL)),
    CHECK ((pending_email IS NULL)=(challenge_hash IS NULL)),
    CHECK ((pending_email IS NULL)=(challenge_expires_at IS NULL))
);

-- Opting out or changing a verified address invalidates its binding. Resolve
-- the actual recipient at dispatch so the queue never stores previous addresses.
CREATE TABLE reader_email_outbox (
    message_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES reader_email ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('verify','welcome','renewed','expiring','expired','grace_ending','feedback')),
    event_key text NOT NULL,
    binding_id uuid NOT NULL,
    membership_expires_at timestamptz,
    days integer CHECK (days BETWEEN 1 AND 3650),
    code text CHECK (code ~ '^[0-9]{6}$'),
    due_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    discard_at timestamptz NOT NULL,
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 6),
    lease_id uuid,
    finished_at timestamptz,
    UNIQUE (user_id,kind,event_key),
    CHECK ((kind='renewed')=(days IS NOT NULL)),
    CHECK ((kind IN ('renewed','expiring','expired','grace_ending'))=(membership_expires_at IS NOT NULL)),
    CHECK ((kind='verify' AND finished_at IS NULL)=(code IS NOT NULL)),
    CHECK (finished_at IS NULL OR lease_id IS NULL)
);
CREATE INDEX reader_email_outbox_due ON reader_email_outbox ((kind='verify') DESC,due_at,message_id)
    WHERE finished_at IS NULL;
CREATE INDEX reader_email_outbox_discard ON reader_email_outbox (discard_at,message_id);

CREATE VIEW reader_email_sendable AS
SELECT o.message_id, o.kind, u.username,
       CASE WHEN o.kind='verify' THEN e.pending_email ELSE e.email END AS recipient,
       o.membership_expires_at,
       o.days,o.code
  FROM reader_email_outbox o JOIN reader_email e USING (user_id) JOIN users u USING (user_id)
 WHERE o.finished_at IS NULL AND o.discard_at>statement_timestamp()
   AND NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
   AND (u.membership_expires_at IS NULL OR u.membership_expires_at+interval '168 hours'>statement_timestamp())
   AND (o.membership_expires_at IS NULL OR o.membership_expires_at=u.membership_expires_at)
   AND CASE WHEN o.kind='verify' THEN o.binding_id=e.challenge_id AND e.guesses<5
         AND e.challenge_expires_at>statement_timestamp()
       ELSE e.enabled AND o.binding_id=e.binding_id END;

CREATE FUNCTION maintain_reader_email_outbox() RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    DELETE FROM reader_email_outbox WHERE message_id IN (
        SELECT message_id FROM reader_email_outbox
         WHERE discard_at<=statement_timestamp()
         ORDER BY discard_at,message_id LIMIT 256 FOR UPDATE SKIP LOCKED
    );
    DELETE FROM reader_email_outbox WHERE message_id IN (
        SELECT o.message_id FROM reader_email_outbox o
         WHERE o.finished_at IS NULL AND NOT EXISTS (
            SELECT FROM reader_email_sendable s WHERE s.message_id=o.message_id
         )
         LIMIT 256 FOR UPDATE SKIP LOCKED
    );
    UPDATE reader_email_outbox
       SET finished_at=statement_timestamp(),lease_id=NULL,code=NULL
     WHERE message_id IN (
        SELECT message_id FROM reader_email_outbox
         WHERE finished_at IS NULL AND attempts=6 AND due_at<=statement_timestamp()
         LIMIT 256 FOR UPDATE SKIP LOCKED
    );
    IF NOT EXISTS (SELECT FROM smtp_settings WHERE singleton AND enabled) THEN RETURN; END IF;

    -- Each window is half-open. A worker coming back during a window can
    -- enqueue the reminder with the current expiry and recipient binding.
    WITH windows(kind,earliest_expiry,latest_expiry,keep_for) AS (
        VALUES
            ('expiring',interval '0',interval '72 hours',interval '0'),
            ('expired',interval '-144 hours',interval '0',interval '144 hours'),
            ('grace_ending',interval '-168 hours',interval '-144 hours',interval '168 hours')
    ), eligible AS (
        SELECT u.user_id,w.kind,e.binding_id,u.membership_expires_at AS expiry,w.keep_for,
               extract(epoch FROM u.membership_expires_at)::text AS event_key
          FROM windows w JOIN users u
            ON u.membership_expires_at>statement_timestamp()+w.earliest_expiry
           AND u.membership_expires_at<=statement_timestamp()+w.latest_expiry
          JOIN reader_email e USING (user_id)
         WHERE NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND e.enabled AND e.binding_id IS NOT NULL
           AND NOT EXISTS (SELECT FROM reader_email_outbox o
                            WHERE o.user_id=u.user_id AND o.kind=w.kind
                              AND o.event_key=extract(epoch FROM u.membership_expires_at)::text)
         ORDER BY u.membership_expires_at,u.user_id,w.kind
         LIMIT 128 FOR NO KEY UPDATE OF u SKIP LOCKED
    )
    INSERT INTO reader_email_outbox(user_id,kind,event_key,binding_id,membership_expires_at,discard_at)
    SELECT user_id,kind,event_key,binding_id,expiry,expiry+keep_for FROM eligible
    ON CONFLICT (user_id,kind,event_key) DO NOTHING;
END $$;
REVOKE ALL ON FUNCTION maintain_reader_email_outbox() FROM PUBLIC;

CREATE FUNCTION clean_reader_email_on_user_update() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    IF OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL THEN
        DELETE FROM reader_email WHERE user_id=NEW.user_id;
    ELSIF OLD.disabled_at IS DISTINCT FROM NEW.disabled_at AND NEW.disabled_at IS NOT NULL THEN
        UPDATE reader_email SET binding_id=gen_random_uuid() WHERE user_id=NEW.user_id AND binding_id IS NOT NULL;
        DELETE FROM reader_email_outbox WHERE user_id=NEW.user_id AND finished_at IS NULL;
    ELSIF OLD.membership_expires_at IS DISTINCT FROM NEW.membership_expires_at THEN
        DELETE FROM reader_email_outbox WHERE user_id=NEW.user_id AND finished_at IS NULL
          AND membership_expires_at IS NOT NULL AND membership_expires_at IS DISTINCT FROM NEW.membership_expires_at;
    END IF;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION clean_reader_email_on_user_update() FROM PUBLIC;
CREATE TRIGGER clean_reader_email_on_user_update
AFTER UPDATE OF erased_at,disabled_at,membership_expires_at ON users
FOR EACH ROW EXECUTE FUNCTION clean_reader_email_on_user_update();
-- migration: 0034_mail_templates
CREATE TABLE mail_templates (
    kind text PRIMARY KEY CHECK (kind IN
        ('verify', 'welcome', 'renewed', 'expiring', 'expired', 'grace_ending', 'feedback', 'test')),
    subject text NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 160 AND subject !~ '[[:cntrl:]]'),
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 4000)
);
-- migration: 0035_builtin_plugins
CREATE TABLE builtin_plugins (
    id text PRIMARY KEY,
    enabled boolean NOT NULL DEFAULT false
);

INSERT INTO builtin_plugins (id) VALUES ('audiobookshelf');

ALTER TABLE devices ADD COLUMN plugin_id text REFERENCES builtin_plugins (id);
CREATE INDEX devices_active_plugin ON devices (plugin_id)
    WHERE plugin_id IS NOT NULL AND revoked_at IS NULL;
-- migration: 0036_plugin_packages
CREATE TABLE plugin_packages (
    id text PRIMARY KEY CHECK (id COLLATE "C" ~ '^[a-z][a-z0-9]*(-[a-z0-9]+)*$'
        AND char_length(id) BETWEEN 3 AND 64 AND id <> 'audiobookshelf'),
    manifest jsonb NOT NULL CHECK (jsonb_typeof(manifest) = 'object'
        AND manifest->>'id' IS NOT DISTINCT FROM id
        AND manifest->'schema_version' IS NOT DISTINCT FROM '1'::jsonb
        AND octet_length(manifest::text) <= 32768),
    digest text NOT NULL CHECK (digest COLLATE "C" ~ '^[0-9a-f]{64}$'),
    revision uuid NOT NULL,
    enabled boolean NOT NULL DEFAULT false,
    installed_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
-- migration: 0037_library_administration
-- All existing readers, including the media and playback services, continue to
-- authorize against library_grants and library_downloaders. Only pairs covered
-- by at least one group need an additional copy of the user's direct rights.
CREATE TABLE access_groups (
    group_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 64),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 256),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    retired_at timestamptz
);
CREATE UNIQUE INDEX access_group_names ON access_groups (lower(name)) WHERE retired_at IS NULL;

CREATE TABLE access_group_rights (
    group_id uuid NOT NULL REFERENCES access_groups,
    library_id uuid NOT NULL REFERENCES libraries,
    can_read boolean NOT NULL,
    can_play boolean NOT NULL,
    can_download boolean NOT NULL,
    can_edit boolean NOT NULL,
    can_manage boolean NOT NULL,
    can_publish boolean NOT NULL,
    PRIMARY KEY (group_id, library_id),
    CHECK (can_read OR (NOT can_play AND NOT can_download)),
    CHECK (can_read OR can_edit OR can_manage OR can_publish)
);
CREATE TABLE access_group_members (
    group_id uuid NOT NULL REFERENCES access_groups,
    user_id uuid NOT NULL REFERENCES users,
    PRIMARY KEY (group_id, user_id)
);
CREATE INDEX access_memberships ON access_group_members (user_id, group_id);
CREATE TABLE individual_grants (
    user_id uuid NOT NULL REFERENCES users,
    library_id uuid NOT NULL REFERENCES libraries,
    assigned boolean NOT NULL,
    can_read boolean NOT NULL,
    can_play boolean,
    can_download boolean NOT NULL,
    can_edit boolean,
    can_manage boolean NOT NULL,
    can_publish boolean,
    PRIMARY KEY (user_id, library_id),
    CHECK (NOT can_download OR can_read)
);

-- Run in the membership/grant transaction, after locking the affected users.
-- The old nullable permission defaults are preserved when the last group leaves.
CREATE FUNCTION apply_access_groups(affected uuid[]) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    INSERT INTO individual_grants
        (user_id,library_id,assigned,can_read,can_play,can_download,can_edit,can_manage,can_publish)
    SELECT m.user_id,m.library_id,g.user_id IS NOT NULL,COALESCE(g.can_read,false),
        g.can_play,d.user_id IS NOT NULL,g.can_edit,COALESCE(g.can_manage,false),g.can_publish
    FROM (SELECT DISTINCT user_id,library_id FROM access_group_members JOIN access_group_rights USING(group_id)
          WHERE user_id = ANY(affected)) m
    LEFT JOIN library_grants g USING(user_id,library_id)
    LEFT JOIN library_downloaders d USING(user_id,library_id)
    ON CONFLICT DO NOTHING;

    WITH inherited AS (
        SELECT user_id,library_id,bool_or(can_read) AS r,bool_or(can_play) AS p,
               bool_or(can_edit) AS e,bool_or(can_manage) AS m,bool_or(can_publish) AS pub
        FROM access_group_members JOIN access_group_rights USING(group_id)
        WHERE user_id = ANY(affected) GROUP BY user_id,library_id
    )
    INSERT INTO library_grants(user_id,library_id,can_read,can_play,can_edit,can_manage,can_publish)
    SELECT i.user_id,i.library_id,
        i.can_read OR COALESCE(h.r,false),
        CASE WHEN h.r IS NULL THEN i.can_play ELSE (i.can_read AND COALESCE(i.can_play,true)) OR h.p END,
        CASE WHEN h.r IS NULL THEN i.can_edit ELSE COALESCE(i.can_edit,i.can_manage) OR h.e END,
        i.can_manage OR COALESCE(h.m,false),
        CASE WHEN h.r IS NULL THEN i.can_publish ELSE COALESCE(i.can_publish,i.can_manage) OR h.pub END
    FROM individual_grants i LEFT JOIN inherited h USING(user_id,library_id)
    WHERE i.user_id = ANY(affected) AND (i.assigned OR h.r IS NOT NULL)
    ORDER BY i.user_id,i.library_id
    ON CONFLICT (user_id,library_id) DO UPDATE SET
        can_read=excluded.can_read,can_play=excluded.can_play,can_edit=excluded.can_edit,
        can_manage=excluded.can_manage,can_publish=excluded.can_publish
    WHERE (library_grants.can_read,library_grants.can_play,library_grants.can_edit,
           library_grants.can_manage,library_grants.can_publish) IS DISTINCT FROM
          (excluded.can_read,excluded.can_play,excluded.can_edit,excluded.can_manage,excluded.can_publish);

    DELETE FROM library_downloaders d USING individual_grants i
    WHERE (i.user_id,i.library_id)=(d.user_id,d.library_id) AND i.user_id = ANY(affected)
      AND NOT i.can_download AND NOT EXISTS (
          SELECT FROM access_group_members m JOIN access_group_rights r USING(group_id)
          WHERE m.user_id=i.user_id AND r.library_id=i.library_id AND r.can_download);

    INSERT INTO library_downloaders(user_id,library_id)
    SELECT user_id,library_id FROM individual_grants WHERE user_id = ANY(affected) AND can_download
    UNION
    SELECT user_id,library_id FROM access_group_members JOIN access_group_rights USING(group_id)
    WHERE user_id = ANY(affected) AND can_download
    ON CONFLICT DO NOTHING;

    WITH obsolete AS (
        DELETE FROM individual_grants i WHERE i.user_id = ANY(affected) AND NOT EXISTS (
            SELECT FROM access_group_members m JOIN access_group_rights r USING(group_id)
            WHERE m.user_id=i.user_id AND r.library_id=i.library_id)
        RETURNING user_id,library_id,assigned
    )
    DELETE FROM library_grants g USING obsolete o
    WHERE (g.user_id,g.library_id)=(o.user_id,o.library_id) AND NOT o.assigned;
END $$;
REVOKE ALL ON FUNCTION apply_access_groups(uuid[]) FROM PUBLIC;

CREATE FUNCTION forget_access_groups() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM individual_grants WHERE user_id=NEW.user_id;
    WITH previous AS (
        DELETE FROM access_group_members WHERE user_id=NEW.user_id RETURNING group_id
    )
    UPDATE access_groups SET revision=revision+1,updated_at=clock_timestamp()
    WHERE group_id IN (SELECT group_id FROM previous);
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION forget_access_groups() FROM PUBLIC;
CREATE TRIGGER erase_access_groups AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION forget_access_groups();

ALTER TABLE invitations ADD COLUMN group_id uuid REFERENCES access_groups,
    ADD CHECK (group_id IS NULL OR library_id IS NULL);
CREATE INDEX invitations_by_group ON invitations (group_id) WHERE group_id IS NOT NULL AND revoked_at IS NULL;

-- Keep object identities needed by credentials and playback history after the
-- owner removes a device. A removed device can never become active again.
ALTER TABLE devices ADD COLUMN removed_at timestamptz,
    ADD CHECK (removed_at IS NULL OR revoked_at IS NOT NULL);
CREATE INDEX devices_visible ON devices (user_id,created_at,device_id) WHERE removed_at IS NULL;

-- Removing a row from one history never clears the other party's history.
ALTER TABLE account_events ADD COLUMN hidden_from_subject boolean NOT NULL DEFAULT false,
    ADD COLUMN hidden_from_audit boolean NOT NULL DEFAULT false;
CREATE FUNCTION routine_account_event(kind text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT kind IN ('signed_in','signed_out','device_revoked','devices_removed','email_challenge',
                    'job_submitted','catalog_batch_item_saved','feedback_reviewed')
$$;
CREATE INDEX routine_account_events_expiry ON account_events(occurred_at) WHERE routine_account_event(action);
CREATE INDEX removed_routine_events ON account_events(event_id)
    WHERE routine_account_event(action) AND hidden_from_audit AND (hidden_from_subject OR subject IS NULL);
CREATE INDEX important_account_events ON account_events(event_id DESC) WHERE NOT routine_account_event(action);
CREATE TABLE audit_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    routine_days integer NOT NULL DEFAULT 30 CHECK (routine_days IN (7,14,30,60,90,180)),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0)
);
INSERT INTO audit_policy DEFAULT VALUES;

-- In addition to the existing 180-day maximum. Bound maintenance work and never
-- take the audit rows used to reconstruct invite redemptions out of circulation.
CREATE FUNCTION expire_routine_events() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
    DELETE FROM account_events WHERE event_id IN (
        SELECT event_id FROM account_events WHERE routine_account_event(action)
        AND occurred_at < statement_timestamp()-make_interval(days=>(SELECT routine_days FROM audit_policy))
        ORDER BY occurred_at LIMIT 500 FOR UPDATE SKIP LOCKED);
    -- A separate narrow index avoids walking every unexpired event on each tick.
    DELETE FROM account_events WHERE event_id IN (
        SELECT event_id FROM account_events WHERE routine_account_event(action)
        AND hidden_from_audit AND (hidden_from_subject OR subject IS NULL)
        ORDER BY event_id LIMIT 500 FOR UPDATE SKIP LOCKED)
$$;
REVOKE ALL ON FUNCTION expire_routine_events() FROM PUBLIC;

-- A directory may use a marker on the configured read-only parent. Pin both
-- the marker and the individual directory's device/inode at registration.
ALTER TABLE library_roots ADD COLUMN marker_root text,
    ADD CHECK (marker_root IS NULL OR (left(marker_root,1)='/' AND marker_root<>'/'
        AND starts_with(absolute_path,marker_root||'/'))),
    ADD COLUMN detached_at timestamptz,
    DROP CONSTRAINT library_roots_absolute_path_key;
CREATE UNIQUE INDEX bound_library_roots ON library_roots(absolute_path) WHERE detached_at IS NULL;
ALTER TABLE scan_jobs ADD COLUMN target_root_id uuid,
    ADD COLUMN automatic boolean NOT NULL DEFAULT false CHECK (NOT automatic OR kind='scan'),
    ADD COLUMN quiet boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT quiet OR (automatic AND state='succeeded' AND catalog_writes=0
        AND generation=1 AND error_code IS NULL)),
    ADD FOREIGN KEY (library_id,target_root_id) REFERENCES library_roots(library_id,root_id),
    ADD CHECK (target_root_id IS NULL OR (kind='scan' AND target_item_id IS NULL));
-- Reconciliations can run many times a day. Keep the primary list fast
-- without losing successful no-op runs or their evidence in the full history.
CREATE INDEX scan_jobs_changes_page ON scan_jobs (submitted_at DESC,job_id DESC) WHERE NOT quiet;
CREATE OR REPLACE FUNCTION digest_job_parameters() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    NEW.parameters_sha256 := sha256(convert_to(CASE NEW.kind
        WHEN 'scan' THEN 'scan:' || NEW.library_id::text || ':' || NEW.mode
            || COALESCE(':root:' || NEW.target_root_id::text,'')
        WHEN 'cleanup' THEN 'cleanup:' || NEW.mode
        ELSE 'derived:' || NEW.generation_spec::text
    END, 'UTF8'));
    RETURN NEW;
END $$;
DROP TRIGGER scan_jobs_parameters_digest ON scan_jobs;
CREATE TRIGGER scan_jobs_parameters_digest
BEFORE INSERT OR UPDATE OF kind,library_id,mode,generation_spec,target_root_id ON scan_jobs
FOR EACH ROW EXECUTE FUNCTION digest_job_parameters();

-- Serialize with CLI registration, worker scheduling and job submission. Keep
-- write access to root identities out of both service roles.
CREATE FUNCTION bind_scan_directory(actor uuid, existing uuid, new_name text, folder text,
    dev text, ino text, stamp uuid, parent text) RETURNS uuid
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE lib uuid; bound uuid;
BEGIN
    IF (existing IS NULL) = (new_name IS NULL) OR folder='/' OR
        NOT EXISTS (SELECT FROM users WHERE user_id=actor AND is_operator AND disabled_at IS NULL AND erased_at IS NULL)
        OR (existing IS NOT NULL AND NOT EXISTS (
            SELECT FROM library_grants WHERE user_id=actor AND library_id=existing AND can_manage))
    THEN RETURN NULL; END IF;
    PERFORM pg_advisory_xact_lock(6064872021);
    LOCK TABLE library_roots IN SHARE ROW EXCLUSIVE MODE;
    IF EXISTS (SELECT FROM library_roots WHERE detached_at IS NULL AND (
        absolute_path=folder OR starts_with(absolute_path,folder||'/') OR starts_with(folder,absolute_path||'/')
        OR (device=dev AND inode=ino)
        OR (marker=stamp AND (parent IS NULL OR marker_root IS DISTINCT FROM parent))))
        OR (SELECT count(*) FROM library_roots WHERE detached_at IS NULL) >= 1024
        OR EXISTS (SELECT FROM scan_jobs WHERE kind='scan' AND library_id=existing
                   AND state IN ('queued','retry_wait','running','cancel_requested'))
    THEN RETURN NULL; END IF;
    IF existing IS NULL THEN
        IF EXISTS (SELECT FROM libraries WHERE lower(name)=lower(new_name)) THEN RETURN NULL; END IF;
        INSERT INTO libraries(name) VALUES(new_name) RETURNING library_id INTO lib;
        INSERT INTO library_grants(user_id,library_id,can_read,can_play,can_manage)
            VALUES(actor,lib,true,true,true);
    ELSE
        lib := existing;
        UPDATE libraries SET availability=CASE
            WHEN EXISTS (SELECT FROM library_roots WHERE library_id=lib AND detached_at IS NULL
                         AND availability<>'unknown') THEN 'degraded' ELSE 'unknown' END
            WHERE library_id=lib;
    END IF;
    INSERT INTO library_roots(library_id,absolute_path,device,inode,marker,marker_root)
        VALUES(lib,folder,dev,ino,stamp,parent) RETURNING root_id INTO bound;
    RETURN bound;
END $$;
REVOKE ALL ON FUNCTION bind_scan_directory(uuid,uuid,text,text,text,text,uuid,text) FROM PUBLIC;

CREATE FUNCTION detach_scan_directory(actor uuid, lib uuid, bound uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(6064872021);
    LOCK TABLE library_roots IN SHARE ROW EXCLUSIVE MODE;
    IF NOT EXISTS (SELECT FROM users u JOIN library_grants g USING(user_id)
                   WHERE u.user_id=actor AND u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
                   AND g.library_id=lib AND g.can_manage)
        OR EXISTS (SELECT FROM scan_jobs WHERE kind='scan' AND library_id=lib
                   AND state IN ('queued','retry_wait','running','cancel_requested'))
        OR EXISTS (SELECT FROM scan_locations WHERE root_id=bound)
    THEN RETURN false; END IF;
    UPDATE library_roots SET detached_at=clock_timestamp()
        WHERE root_id=bound AND library_id=lib AND detached_at IS NULL;
    IF NOT FOUND THEN RETURN false; END IF;
    UPDATE libraries SET availability=(SELECT CASE
        WHEN bool_and(availability='online') THEN 'online'
        WHEN bool_and(availability='offline') THEN 'offline'
        WHEN count(*)=0 OR bool_and(availability='unknown') THEN 'unknown'
        ELSE 'degraded' END FROM library_roots WHERE library_id=lib AND detached_at IS NULL)
        WHERE library_id=lib;
    RETURN true;
END $$;
REVOKE ALL ON FUNCTION detach_scan_directory(uuid,uuid,uuid) FROM PUBLIC;
-- migration: 0038_invitations_and_avatars
-- A batch is both the operator's unit of work and the durable resume point.
-- Only digests are stored for the codes. Never extend the life of a legacy code.
CREATE TABLE invite_batches (
    batch_id uuid PRIMARY KEY,
    created_by uuid NOT NULL REFERENCES users,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    note text NOT NULL DEFAULT '' CHECK (length(note) <= 64),
    quantity bigint NOT NULL CHECK (quantity > 0),
    generated bigint NOT NULL DEFAULT 0 CHECK (generated BETWEEN 0 AND quantity),
    library_id uuid REFERENCES libraries,
    group_id uuid REFERENCES access_groups,
    group_revision bigint,
    membership_days integer CHECK (membership_days BETWEEN 1 AND 3650),
    cancelled_at timestamptz,
    CHECK (library_id IS NULL OR group_id IS NULL)
);
CREATE INDEX invite_batches_recent ON invite_batches (created_at DESC, batch_id);
CREATE INDEX invite_batches_pending_group ON invite_batches (group_id)
    WHERE group_id IS NOT NULL AND cancelled_at IS NULL AND generated < quantity;

INSERT INTO invite_batches(batch_id,created_by,created_at,quantity,generated,library_id,group_id,membership_days)
SELECT invite_id,created_by,created_at,1,1,library_id,group_id,membership_days FROM invitations;
ALTER TABLE invitations RENAME COLUMN expires_at TO legacy_until;
ALTER TABLE invitations ALTER COLUMN legacy_until DROP NOT NULL,
    ADD COLUMN batch_id uuid REFERENCES invite_batches,
    ADD COLUMN position bigint NOT NULL DEFAULT 1 CHECK (position>0);
UPDATE invitations SET batch_id=invite_id;
ALTER TABLE invitations ALTER COLUMN batch_id SET NOT NULL,
    ADD UNIQUE (batch_id, position);

-- All new codes work until consumed or revoked. Older, time-limited codes
-- retain their original restriction, including those already invalid on upgrade.
CREATE VIEW invite_state WITH (security_invoker = true) AS
SELECT i.*,CASE
    WHEN uses>=max_uses THEN 'used'
    WHEN revoked_at IS NOT NULL OR legacy_until<=statement_timestamp() THEN 'revoked'
    ELSE 'active' END AS status
FROM invitations i;

CREATE INDEX account_events_by_invite ON account_events ((details->>'invite_id'),event_id DESC)
    WHERE action='account_joined' AND details->>'invite_id' IS NOT NULL;
ALTER TABLE auth_budgets DROP CONSTRAINT auth_budgets_lane_check,
    ADD CHECK (lane IN ('login','join','recover','enroll','invite'));

CREATE TABLE account_avatars (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    avatar_id uuid NOT NULL DEFAULT gen_random_uuid(),
    jpeg bytea NOT NULL CHECK (octet_length(jpeg) BETWEEN 1 AND 131072)
);

CREATE FUNCTION forget_avatar() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM account_avatars WHERE user_id=NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION forget_avatar() FROM PUBLIC;
CREATE TRIGGER erase_avatar AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION forget_avatar();

-- ICU secondary strength preserves accents and ignores case. Never merge
-- identities that already existed with the same spelling in different cases.
ALTER TABLE users ADD COLUMN legacy_name_collision boolean NOT NULL DEFAULT false;
WITH collisions AS (
    SELECT username COLLATE library_name_order AS name
    FROM users GROUP BY 1 HAVING count(*)>1
)
UPDATE users u SET legacy_name_collision=true FROM collisions c
WHERE u.username COLLATE library_name_order=c.name;

CREATE UNIQUE INDEX users_login_name ON users (username COLLATE library_name_order)
    WHERE NOT legacy_name_collision;
CREATE INDEX users_legacy_login_name ON users (username COLLATE library_name_order)
    WHERE legacy_name_collision;

-- Old collisions can only shrink. Keep their spellings reserved for as long
-- as a member of the collision still exists, including for direct inserts.
CREATE FUNCTION reserve_legacy_login_name() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF EXISTS (SELECT FROM users WHERE legacy_name_collision
               AND username COLLATE library_name_order = NEW.username) THEN
        RETURN NULL;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER reserve_legacy_login_name BEFORE INSERT ON users
FOR EACH ROW EXECUTE FUNCTION reserve_legacy_login_name();
-- migration: 0039_registration_email
ALTER TABLE smtp_settings ADD COLUMN registration_email_required boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT registration_email_required OR enabled);
ALTER TABLE mail_templates DROP CONSTRAINT mail_templates_kind_check,
    ADD CHECK (kind IN ('signup', 'verify', 'welcome', 'renewed', 'expiring', 'expired', 'grace_ending', 'feedback', 'test'));
ALTER TABLE auth_budgets DROP CONSTRAINT auth_budgets_lane_check,
    ADD CHECK (lane IN ('login','join','recover','enroll','invite','signup_email'));

-- No account exists until registration commits. Keep only a rate-limit key
-- and a keyed verifier, never a submitted address or a deliverable code.
CREATE TABLE registration_codes (
    address_key bytea PRIMARY KEY CHECK (octet_length(address_key)=32),
    challenge_id uuid NOT NULL,
    code_hash bytea NOT NULL CHECK (octet_length(code_hash)=32),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 5),
    resend_at timestamptz NOT NULL,
    valid_until timestamptz NOT NULL
);
CREATE INDEX registration_codes_cleanup ON registration_codes(valid_until);

-- Keep a selective lookup for old and new names in a single login query.
CREATE INDEX users_name_lookup ON users (username COLLATE library_name_order);
-- migration: 0040_default_access_group
-- A built-in reader group is identified by its flag, never by a user-editable
-- name. Do not silently adopt an existing group or expand old library grants.
ALTER TABLE access_groups ADD COLUMN is_default boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT default_group_active CHECK (NOT is_default OR retired_at IS NULL);
CREATE UNIQUE INDEX one_default_access_group ON access_groups (is_default) WHERE is_default;

DO $$
DECLARE
    title text := '默认角色组';
    suffix integer := 0;
BEGIN
    WHILE EXISTS (SELECT FROM access_groups WHERE retired_at IS NULL AND lower(name) = lower(title)) LOOP
        suffix := suffix + 1;
        title := '默认角色组（系统' || suffix || '）';
    END LOOP;
    INSERT INTO access_groups (name, is_default) VALUES (title, true);
END $$;

-- An explicitly configured grant for open registration follows the new
-- default role. The group starts with no members, so existing users keep
-- their previous effective permissions.
INSERT INTO access_group_rights
    (group_id, library_id, can_read, can_play, can_download, can_edit, can_manage, can_publish)
SELECT group_id, default_library, true, true, false, false, false, false
FROM access_groups CROSS JOIN site_rules WHERE is_default AND default_library IS NOT NULL;

ALTER TABLE site_rules ADD COLUMN default_group_id uuid REFERENCES access_groups;
UPDATE site_rules SET default_group_id = (SELECT group_id FROM access_groups WHERE is_default), version = version + 1;
ALTER TABLE site_rules ALTER COLUMN default_group_id SET NOT NULL,
    DROP COLUMN default_download, DROP COLUMN default_library;
-- migration: 0041_group_limits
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
-- migration: 0042_record_cleanup
-- Remove spent/revoked codes, never a usable credential or an unfinished batch.
-- A drained batch retains its idempotency key and pagination anchor. Retrying
-- the original request must not issue another batch after history is cleared.
CREATE FUNCTION remove_invitation_records(whole_batch uuid, codes uuid[]) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    affected uuid[];
    n bigint;
BEGIN
    IF (whole_batch IS NULL) = (codes IS NULL)
        OR cardinality(codes) NOT BETWEEN 1 AND 10000 THEN
        RAISE EXCEPTION 'invalid invitation selection' USING ERRCODE='22023';
    END IF;
    IF whole_batch IS NOT NULL THEN
        affected := ARRAY[whole_batch];
    ELSE
        SELECT array_agg(DISTINCT batch_id) INTO affected FROM invitations
        WHERE invite_id = ANY(codes);
    END IF;
    -- Serialize partial deletes so even two simultaneous last-code removals
    -- leave a cancelled receipt. Use the same batch-before-code order as revoke.
    PERFORM 1 FROM invite_batches WHERE batch_id=ANY(affected)
        ORDER BY batch_id FOR NO KEY UPDATE;
    IF EXISTS (SELECT FROM invite_batches WHERE batch_id=ANY(affected)
                  AND cancelled_at IS NULL AND generated<quantity)
        OR EXISTS (SELECT FROM invite_state WHERE status='active'
                  AND (batch_id=whole_batch OR invite_id=ANY(codes))) THEN
        RETURN -1;
    END IF;
    DELETE FROM invitations i
        WHERE (i.batch_id=whole_batch OR i.invite_id=ANY(codes))
          AND (i.uses>=i.max_uses OR i.revoked_at IS NOT NULL OR i.legacy_until<=statement_timestamp());
    GET DIAGNOSTICS n = ROW_COUNT;
    IF n>0 THEN
        UPDATE invite_batches b SET cancelled_at=coalesce(cancelled_at,statement_timestamp()),
            note='',membership_days=NULL,group_id=NULL,group_revision=NULL,library_id=NULL
        WHERE b.batch_id=ANY(affected)
          AND NOT EXISTS (SELECT FROM invitations i WHERE i.batch_id=b.batch_id);
    END IF;
    RETURN n;
END $$;
REVOKE ALL ON FUNCTION remove_invitation_records(uuid,uuid[]) FROM PUBLIC;

-- Job IDs remain valid for retries, artifact ownership and idempotent writes.
-- Hiding a finished job affects only the operator who removed the history.
CREATE TABLE hidden_job_records (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    job_id uuid NOT NULL REFERENCES scan_jobs ON DELETE CASCADE,
    PRIMARY KEY (user_id,job_id)
);
CREATE INDEX hidden_job_records_by_job ON hidden_job_records(job_id);
CREATE FUNCTION forget_job_records() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    DELETE FROM hidden_job_records WHERE user_id=NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION forget_job_records() FROM PUBLIC;
CREATE TRIGGER erase_job_records AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION forget_job_records();

-- Keep delivery and feedback records independent of each inbox. A later
-- revision reappears automatically, even if a closed case is reopened.
ALTER TABLE feedback_notifications ADD COLUMN dismissed boolean NOT NULL DEFAULT false;
ALTER TABLE feedback ADD COLUMN reader_hidden_revision bigint,
                     ADD COLUMN admin_hidden_revision bigint;

-- Progress, completion, sync receipts and analytics survive a reader clearing
-- their history. A new revision becomes visible again on the next listen.
ALTER TABLE user_progress ADD COLUMN hidden_revision bigint;
ALTER TABLE user_completion ADD COLUMN hidden_revision bigint;
ALTER TABLE playback_events ADD COLUMN hidden_from_history boolean NOT NULL DEFAULT false;
-- migration: 0043_audiobook_recognition
-- ABS metadata handlers run in order, with later, nonempty fields winning.
-- Requiring a permutation avoids silently disabling any source on upgrade.
ALTER TABLE libraries
    ADD COLUMN metadata_precedence text[] NOT NULL DEFAULT
        ARRAY['folderStructure','audioMetatags','nfoFile','txtFiles','opfFile','absMetadata'],
    ADD COLUMN parse_subtitle boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT library_metadata_sources CHECK (
        array_ndims(metadata_precedence)=1 AND cardinality(metadata_precedence)=6
        AND metadata_precedence @> ARRAY['folderStructure','audioMetatags','nfoFile','txtFiles','opfFile','absMetadata']
    );

-- Before this migration only editors could set a volume. Preserve those
-- values, and remember explicit clears when later scans update the sequence.
ALTER TABLE item_entities ADD COLUMN volume_manual boolean NOT NULL DEFAULT false;
UPDATE item_entities SET volume_manual=true WHERE volume IS NOT NULL;
-- migration: 0044_global_scanner_subtitle
-- Audiobookshelf's scannerParseSubtitle is server-wide. Carry over an
-- existing opt-in only if every library opted in. New or mixed sites use
-- the upstream default. Keep the 0043 values for administrators to inspect.
ALTER TABLE site_rules
    ADD COLUMN scanner_parse_subtitle boolean NOT NULL DEFAULT false;

UPDATE site_rules SET scanner_parse_subtitle=true, version=version+1
WHERE (SELECT bool_and(parse_subtitle) FROM libraries) IS TRUE;

COMMENT ON COLUMN libraries.parse_subtitle IS
    'Historical 0043 setting. Only site_rules.scanner_parse_subtitle is used by scans.';
-- migration: 0045_membership_rewards
-- Leave every existing site's rate and balance untouched. New earning rules
-- and discounts require an explicit opt-in even where renewals are enabled.
ALTER TABLE site_rules
    ADD COLUMN checkin_points integer NOT NULL DEFAULT 0 CHECK (checkin_points BETWEEN 0 AND 1000000),
    ADD COLUMN streak_bonus integer NOT NULL DEFAULT 0 CHECK (streak_bonus BETWEEN 0 AND 1000000),
    ADD COLUMN listen_minutes integer NOT NULL DEFAULT 30 CHECK (listen_minutes BETWEEN 1 AND 1440),
    ADD COLUMN listen_points integer NOT NULL DEFAULT 0 CHECK (listen_points BETWEEN 0 AND 1000000),
    ADD COLUMN weekly_bonus integer NOT NULL DEFAULT 0 CHECK (weekly_bonus BETWEEN 0 AND 1000000),
    ADD COLUMN week_discount integer NOT NULL DEFAULT 0 CHECK (week_discount BETWEEN 0 AND 90),
    ADD COLUMN month_discount integer NOT NULL DEFAULT 0 CHECK (month_discount BETWEEN 0 AND 90),
    ADD COLUMN year_discount integer NOT NULL DEFAULT 0 CHECK (year_discount BETWEEN 0 AND 90),
    ADD CHECK (checkin_points>0 OR streak_bonus=0),
    ADD CHECK (listen_points>0 OR weekly_bonus=0);

-- Keep a single immutable ledger. The site day and task identify a claim
-- across devices and retries regardless of the idempotency key.
ALTER TABLE membership_point_events
    ADD COLUMN reward_date date,
    ADD COLUMN reward_step integer,
    ADD COLUMN reward_bonus integer,
    DROP CONSTRAINT membership_point_events_check,
    ADD CONSTRAINT membership_point_event_shape CHECK (
        CASE WHEN kind IN ('checkin','listening') THEN
            actor=user_id AND reward_date IS NOT NULL AND reward_step IS NOT NULL
            AND reward_step>=1 AND (kind<>'listening' OR reward_step<=7)
            AND reward_bonus IS NOT NULL AND reward_bonus BETWEEN 0 AND 1000000
            AND delta>reward_bonus AND delta-reward_bonus<=1000000
            AND reason IS NOT NULL AND days IS NULL AND max_points IS NULL
            AND membership_expires_at IS NULL
        ELSE reward_date IS NULL AND reward_step IS NULL AND reward_bonus IS NULL AND
            CASE kind
            WHEN 'adjust' THEN delta<>0 AND reason IS NOT NULL AND days IS NULL
                AND max_points IS NULL AND membership_expires_at IS NULL
            WHEN 'renew' THEN delta<0 AND reason IS NULL AND days IS NOT NULL
                AND max_points IS NOT NULL AND -delta<=max_points AND membership_expires_at IS NOT NULL
            WHEN 'extend' THEN delta=0 AND reason IS NULL AND days IS NOT NULL
                AND max_points IS NULL AND membership_expires_at IS NOT NULL
            ELSE false END
        END
    );
CREATE UNIQUE INDEX membership_daily_claim
    ON membership_point_events(user_id,kind,reward_date) WHERE reward_date IS NOT NULL;
CREATE INDEX membership_events_by_time ON membership_point_events(created_at);
CREATE INDEX playback_user_listening_time ON playback_events(user_id,committed_at)
    INCLUDE (listened_ms) WHERE entry IS NOT NULL;
-- migration: 0046_geetest
-- Only the API can read the sealed credentials. A fresh install makes no
-- third-party requests until an administrator explicitly enables a scene.
CREATE TABLE geetest_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    enabled boolean NOT NULL DEFAULT false,
    policy jsonb NOT NULL CHECK (jsonb_typeof(policy) = 'object'),
    profiles jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(profiles) = 'object')
);
INSERT INTO geetest_settings(policy) VALUES ('{
    "scenes":{"login":null,"join":null,"registration_code":null,"invite":null,"recover":null,"avatar":null},
    "login_after":0,"invite_after":0,"language":"auto","timeout_ms":10000,
    "hide_success":true,"outside_close":true,"check_ip":false
}');

-- A unique receipt makes concurrent/replayed submissions fail across API instances.
CREATE TABLE geetest_receipts (
    digest bytea PRIMARY KEY CHECK (octet_length(digest)=32),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp()+interval '1 hour',
    upload_hash bytea CHECK (octet_length(upload_hash)=32),
    upload_until timestamptz
);
CREATE INDEX geetest_receipt_expiry ON geetest_receipts(expires_at);
CREATE UNIQUE INDEX geetest_avatar_permit ON geetest_receipts(upload_hash) WHERE upload_hash IS NOT NULL;
-- migration: 0047_user_email_filter
-- Existing addresses and delivery preferences are unaffected.
ALTER TABLE smtp_settings ADD COLUMN email_filter jsonb NOT NULL
    DEFAULT '{"enabled":false,"mode":"allowlist","keywords":""}'
    CHECK (jsonb_typeof(email_filter) = 'object'
        AND email_filter ?& ARRAY['enabled','mode','keywords']
        AND jsonb_typeof(email_filter->'enabled') = 'boolean'
        AND email_filter->>'mode' IN ('allowlist','blocklist')
        AND jsonb_typeof(email_filter->'keywords') = 'string'
        AND length(email_filter->>'keywords') <= 4000
        AND (email_filter->>'enabled' = 'false' OR email_filter->>'keywords' <> ''));
-- migration: 0048_remove_featured_books
DROP TABLE featured_books;
-- migration: 0049_catalog_lookup
-- Installed objects are the steady state. Read the small set of exceptions
-- once per catalog projection, using media_tracks_object to find *all*
-- versions sharing each object, including other editions of the same book.
CREATE INDEX media_contents_pending_snapshot ON media_contents (sha256, size_bytes)
    INCLUDE (snapshot_installed) WHERE snapshot_installed IS NOT TRUE;

CREATE OR REPLACE VIEW media_version_snapshot_states WITH (security_invoker = true) AS
SELECT v.version_id,
       CASE problems.severity
           WHEN 3 THEN 'faulted'
           WHEN 2 THEN 'uninstalled'
           WHEN 1 THEN 'unknown'
           ELSE 'installed'
       END AS state
FROM media_versions v
LEFT JOIN (
    SELECT t.version_id, max(issue.severity) AS severity
    FROM (
        SELECT DISTINCT sha256, size_bytes, 3 AS severity FROM version_snapshot_faults
        UNION ALL
        SELECT sha256, size_bytes, CASE WHEN snapshot_installed IS FALSE THEN 2 ELSE 1 END
        FROM media_contents WHERE snapshot_installed IS NOT TRUE
    ) issue JOIN media_tracks t USING (sha256, size_bytes)
    GROUP BY t.version_id
) problems USING (version_id);

-- New editions of an existing book do not reset its first publication date.
-- Inspect recent candidates using this index, then check for older editions
-- using the existing unique keys starting with item_id.
CREATE INDEX media_versions_newest ON media_versions (created_at DESC, item_id);
-- migration: 0050_original_audio
-- Bind the ordered tracks of a version to read-only originals. A binding
-- belongs to a version, never to a shared digest or to a different library.
CREATE TABLE media_source_versions (
    version_id uuid PRIMARY KEY REFERENCES media_versions ON DELETE CASCADE,
    root_id uuid NOT NULL REFERENCES library_roots,
    binding bytea NOT NULL CHECK (octet_length(binding)=32),
    source_key uuid NOT NULL DEFAULT gen_random_uuid(),
    unavailable boolean NOT NULL DEFAULT false
);
CREATE INDEX media_source_by_root ON media_source_versions(root_id);
CREATE TABLE media_source_tracks (
    version_id uuid NOT NULL REFERENCES media_source_versions ON DELETE CASCADE,
    ordinal integer NOT NULL,
    relative_path text NOT NULL CHECK (relative_path<>'' AND left(relative_path,1)<>'/'),
    stamp text NOT NULL CHECK (stamp<>''),
    PRIMARY KEY(version_id,ordinal),
    FOREIGN KEY(version_id,ordinal) REFERENCES media_tracks(version_id,ordinal)
);

-- A fault in an immutable copy must not disable a separately checked original
-- with the same SHA-256. Keep the old per-object semantics for legacy versions.
CREATE VIEW media_track_access WITH (security_invoker=true) AS
SELECT t.*,s.source_key,
       CASE WHEN s.version_id IS NULL THEN c.snapshot_cache_key ELSE s.source_key END AS snapshot_cache_key,
       coalesce(s.unavailable,c.snapshot_unavailable) AS snapshot_unavailable
FROM media_tracks t
JOIN media_snapshot_access c USING(sha256,size_bytes)
LEFT JOIN media_source_versions s USING(version_id);

CREATE OR REPLACE VIEW media_version_snapshot_states WITH (security_invoker=true) AS
SELECT s.version_id, CASE WHEN s.unavailable THEN 'faulted' ELSE 'installed' END AS state
FROM media_source_versions s
UNION ALL
SELECT v.version_id,
       CASE problems.severity
           WHEN 3 THEN 'faulted'
           WHEN 2 THEN 'uninstalled'
           WHEN 1 THEN 'unknown'
           ELSE 'installed'
       END AS state
FROM media_versions v
LEFT JOIN (
    SELECT t.version_id, max(issue.severity) AS severity
    FROM (
        SELECT DISTINCT sha256, size_bytes, 3 AS severity FROM version_snapshot_faults
        UNION ALL
        SELECT sha256, size_bytes, CASE WHEN snapshot_installed IS FALSE THEN 2 ELSE 1 END
        FROM media_contents WHERE snapshot_installed IS NOT TRUE
    ) issue JOIN media_tracks t USING (sha256, size_bytes)
    -- Do not aggregate source-only catalogs on every home page request.
    WHERE EXISTS (SELECT FROM media_versions x WHERE NOT EXISTS (
        SELECT FROM media_source_versions y WHERE y.version_id=x.version_id))
      AND NOT EXISTS (SELECT FROM media_source_versions y WHERE y.version_id=t.version_id)
    GROUP BY t.version_id
) problems USING (version_id)
WHERE NOT EXISTS (SELECT FROM media_source_versions s WHERE s.version_id=v.version_id);

-- Keep counters independent of the bounded size of an enumeration page.
ALTER TABLE scan_inventory_work ALTER COLUMN entries TYPE bigint, ALTER COLUMN slices TYPE bigint;
-- Store per-directory totals in the same transaction as every page.
-- A new library must not depend on autovacuum collecting planner statistics
-- before the scanner can identify which directories contain audio.
ALTER TABLE scan_inventory_dirs ALTER COLUMN entries TYPE bigint,
    ADD COLUMN track_count bigint NOT NULL DEFAULT 0 CHECK (track_count >= 0);
UPDATE scan_inventory_dirs d SET track_count=found.n
FROM (SELECT dir_id,count(*) AS n FROM scan_inventory_tracks GROUP BY dir_id) found
WHERE found.dir_id=d.dir_id;
ALTER TABLE scan_inventory_dirs DROP CONSTRAINT scan_inventory_dirs_depth_check,
    ADD CONSTRAINT scan_inventory_dirs_depth_check CHECK (depth >= 0);
ALTER TABLE scan_runs ALTER COLUMN walked_entries TYPE bigint, ALTER COLUMN inventory_slices TYPE bigint,
    ALTER COLUMN reused_entries TYPE bigint;
-- migration: 0051_collection_members
-- Web editors can send just the visible slice they are changing. Retain
-- the order, revision and access semantics of already saved collections.
ALTER TABLE user_collections DROP CONSTRAINT user_collections_item_ids_check;
-- migration: 0052_entity_avatars
-- A named entity is stable across scans and distinct for each role.
-- Keep these manual images separate from both book covers and account photos.
CREATE TABLE entity_avatars (
    entity_id uuid PRIMARY KEY REFERENCES named_entities ON DELETE CASCADE,
    avatar_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    jpeg bytea CHECK (octet_length(jpeg) BETWEEN 1 AND 131072),
    image_url text CHECK (image_url LIKE 'https://%'),
    CHECK (num_nonnulls(jpeg, image_url) = 1)
);
-- migration: 0053_avatar_search
-- The operator opts in separately for each site. Only a submitted person
-- search contacts a provider. Enabling the feature never queues a job.
INSERT INTO builtin_plugins (id) VALUES ('avatar-search');
-- migration: 0054_media_policy_packages
-- Existing catalog packages retain their original manifests and digests.
ALTER TABLE plugin_packages DROP CONSTRAINT plugin_packages_check,
    ADD CONSTRAINT plugin_packages_check CHECK (
        jsonb_typeof(manifest) = 'object' AND manifest->>'id' IS NOT DISTINCT FROM id
        AND octet_length(manifest::text) <= 32768
        AND (manifest->'schema_version' IS NOT DISTINCT FROM '1'::jsonb OR
            (manifest->'schema_version' IS NOT DISTINCT FROM '2'::jsonb
             AND jsonb_typeof(manifest->'media') IS NOT DISTINCT FROM 'object'
             AND manifest->'permissions' IS NOT DISTINCT FROM '["media.restrict"]'::jsonb))),
    ADD COLUMN settings jsonb NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(settings) = 'object' AND octet_length(settings::text) <= 8192);
CREATE UNIQUE INDEX plugin_packages_media_active ON plugin_packages ((true))
    WHERE enabled AND manifest->'schema_version' = '2'::jsonb;

-- Rows from earlier releases have no trustworthy channel. They can sync
-- progress as before, but will be retired on first policy activation.
ALTER TABLE playback_sessions ADD COLUMN media_channel text CHECK (
    media_channel IN ('web','app','bound_app','audiobookshelf'));
ALTER TABLE download_leases ADD COLUMN media_channel text CHECK (
    media_channel IN ('web','public_api','app','bound_app'));
-- migration: 0055_telegram_bot
-- This integration is private to a single operator. There is no web session,
-- device credential, chat transcript or plaintext bot token in this table.
INSERT INTO builtin_plugins (id) VALUES ('telegram-bot');
CREATE TABLE telegram_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991),
    owner_id uuid REFERENCES users,
    chat_id bigint CHECK (chat_id BETWEEN 1 AND 4503599627370495),
    bot_id bigint CHECK (bot_id BETWEEN 1 AND 4503599627370495),
    username text CHECK (username ~ '^[a-zA-Z0-9_]{1,64}$'),
    token_ciphertext bytea CHECK (octet_length(token_ciphertext) BETWEEN 48 AND 256),
    CHECK (num_nonnulls(owner_id,chat_id,bot_id,username,token_ciphertext) IN (0,5)),
    allow_writes boolean NOT NULL DEFAULT false,
    time_zone text NOT NULL DEFAULT 'Asia/Shanghai' CHECK (char_length(time_zone) BETWEEN 1 AND 64),
    digest_minute integer CHECK (digest_minute BETWEEN 0 AND 1439),
    notify_new boolean NOT NULL DEFAULT false,
    notify_updates boolean NOT NULL DEFAULT false,
    notify_failures boolean NOT NULL DEFAULT false,
    enabled_at timestamptz,
    digest_after timestamptz,
    notice_since timestamptz,
    test_after timestamptz,
    -- Fence competing API processes without holding a connection during I/O.
    poller uuid,
    lease_until timestamptz,
    next_update bigint CHECK (next_update >= 0),
    last_poll_at timestamptz,
    last_update_at timestamptz,
    last_command_at timestamptz,
    last_sent_at timestamptz,
    last_failure_at timestamptz,
    last_error text CHECK (last_error ~ '^[a-z_]{1,40}$'),
    retry_at timestamptz,
    commands bigint NOT NULL DEFAULT 0 CHECK (commands>=0),
    sent bigint NOT NULL DEFAULT 0 CHECK (sent>=0),
    quiz_round jsonb CHECK (octet_length(quiz_round::text)<=512),
    quiz_played bigint NOT NULL DEFAULT 0 CHECK (quiz_played>=0),
    quiz_won bigint NOT NULL DEFAULT 0 CHECK (quiz_won BETWEEN 0 AND quiz_played),
    quiz_streak bigint NOT NULL DEFAULT 0 CHECK (quiz_streak BETWEEN 0 AND quiz_won)
);
INSERT INTO telegram_settings DEFAULT VALUES;
-- migration: 0056_telegram_accounts
-- A registration draft belongs to one private Telegram chat. Store hashes only for
-- short-lived invitation, binding and browser secrets. A completed row can never start a session.
CREATE TABLE telegram_registrations (
    bot_id bigint NOT NULL CHECK (bot_id BETWEEN 1 AND 4503599627370495),
    chat_id bigint NOT NULL CHECK (chat_id BETWEEN 1 AND 4503599627370495),
    flow_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    stage text NOT NULL CHECK (stage IN ('invite','username','password','bind','complete')),
    invite_hash bytea CHECK (octet_length(invite_hash)=32),
    username text CHECK (char_length(username) BETWEEN 6 AND 128),
    ticket_hash bytea UNIQUE CHECK (octet_length(ticket_hash)=32),
    code_hash bytea UNIQUE CHECK (octet_length(code_hash)=32),
    expires_at timestamptz NOT NULL,
    user_id uuid UNIQUE REFERENCES users ON DELETE CASCADE,
    registered_at timestamptz,
    created_here boolean NOT NULL DEFAULT false,
    notify_after timestamptz,
    notify_attempts smallint NOT NULL DEFAULT 0 CHECK (notify_attempts BETWEEN 0 AND 4),
    PRIMARY KEY(bot_id,chat_id),
    CHECK ((stage='password')=(ticket_hash IS NOT NULL)),
    CHECK ((stage='bind')=(code_hash IS NOT NULL)),
    CHECK ((stage='password')=(username IS NOT NULL)),
    CHECK ((stage='complete')=(user_id IS NOT NULL)),
    CHECK ((stage='complete')=(registered_at IS NOT NULL)),
    CHECK (stage<>'complete' OR invite_hash IS NULL),
    CHECK (notify_after IS NULL OR user_id IS NOT NULL)
);
CREATE INDEX telegram_draft_expiry ON telegram_registrations(expires_at) WHERE user_id IS NULL;
CREATE INDEX telegram_pending_receipts ON telegram_registrations(notify_after) WHERE notify_after IS NOT NULL;

-- Keep erasure effective even if the Telegram integration is disabled.
CREATE FUNCTION erase_telegram_registration() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
    DELETE FROM telegram_registrations WHERE user_id=NEW.user_id;
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION erase_telegram_registration() FROM PUBLIC;
CREATE TRIGGER erase_telegram_registration AFTER UPDATE OF erased_at ON users
    FOR EACH ROW WHEN (NEW.erased_at IS NOT NULL) EXECUTE FUNCTION erase_telegram_registration();

-- This is an account policy. Migrating the former private integration must
-- never opt a site into freezing its readers. Keep the original AEAD context.
DELETE FROM builtin_plugins WHERE id='telegram-bot';
ALTER TABLE telegram_settings ADD COLUMN enabled boolean NOT NULL DEFAULT false;
ALTER TABLE telegram_settings ADD CONSTRAINT telegram_enabled_has_credentials
    CHECK (NOT enabled OR (token_ciphertext IS NOT NULL AND enabled_at IS NOT NULL));
UPDATE telegram_settings SET revision=revision+1,poller=NULL,lease_until=NULL,enabled_at=NULL,
    last_poll_at=NULL,last_error=NULL,last_failure_at=NULL,retry_at=NULL,last_command_at=NULL,
    last_sent_at=NULL,commands=0,sent=0,test_after=NULL;
ALTER TABLE telegram_settings
    DROP COLUMN allow_writes, DROP COLUMN time_zone, DROP COLUMN digest_minute,
    DROP COLUMN notify_new, DROP COLUMN notify_updates, DROP COLUMN notify_failures,
    DROP COLUMN digest_after, DROP COLUMN notice_since, DROP COLUMN quiz_round,
    DROP COLUMN quiz_played, DROP COLUMN quiz_won, DROP COLUMN quiz_streak;
COMMENT ON COLUMN telegram_settings.chat_id IS 'AEAD context for the stored bot token, never a reader identity or an automatic binding';

-- Every access/refresh transport observes the same policy. Missing settings
-- must fail closed for readers. Operators retain the recovery path.
CREATE FUNCTION telegram_access_allowed(reader uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY INVOKER SET search_path=pg_catalog,public,pg_temp AS $$
    SELECT EXISTS (
        SELECT FROM telegram_settings t WHERE singleton AND (NOT t.enabled OR EXISTS (
            SELECT FROM telegram_registrations b WHERE b.user_id=reader AND b.bot_id=t.bot_id
        ))
    )
$$;
REVOKE ALL ON FUNCTION telegram_access_allowed(uuid) FROM PUBLIC;
-- migration: 0057_telegram_self_service
-- Null uses the built-in menu and never opts a reader into reminders.
ALTER TABLE telegram_settings ADD COLUMN menu jsonb
    CHECK (jsonb_typeof(menu)='object' AND octet_length(menu::text)<=32768);
ALTER TABLE telegram_registrations
    ADD COLUMN expiry_opt_in boolean NOT NULL DEFAULT false,
    ADD COLUMN reminded_for timestamptz,
    ADD CONSTRAINT telegram_reminder_requires_binding
        CHECK (user_id IS NOT NULL OR (NOT expiry_opt_in AND reminded_for IS NULL));
CREATE INDEX telegram_expiry_subscribers ON telegram_registrations(bot_id,user_id) WHERE expiry_opt_in;

-- A confirmation is scoped to the live binding, price, term and current expiry.
-- Issuing another one supersedes the first. An unbind removes it immediately.
CREATE TABLE telegram_renewals (
    flow_id uuid PRIMARY KEY REFERENCES telegram_registrations(flow_id) ON DELETE CASCADE,
    confirmation uuid UNIQUE NOT NULL DEFAULT gen_random_uuid(),
    days integer NOT NULL CHECK (days BETWEEN 1 AND 3650),
    price bigint NOT NULL CHECK (price BETWEEN 1 AND 9007199254740991),
    membership_expires_at timestamptz NOT NULL,
    valid_until timestamptz NOT NULL DEFAULT (now()+interval '5 minutes')
);
CREATE INDEX telegram_confirmation_expiry ON telegram_renewals(valid_until);

-- At most one ten-minute game per binding. No titles, chat text or permanent
-- scores. A digest lets us discard a question if its metadata has changed.
CREATE TABLE telegram_quizzes (
    flow_id uuid PRIMARY KEY REFERENCES telegram_registrations(flow_id) ON DELETE CASCADE,
    question uuid UNIQUE NOT NULL DEFAULT gen_random_uuid(),
    choices uuid[] NOT NULL CHECK (cardinality(choices)=3),
    clues uuid[] NOT NULL CHECK (cardinality(clues) BETWEEN 1 AND 5),
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint)=32),
    score smallint NOT NULL CHECK (score>=0 AND score<cardinality(clues)),
    valid_until timestamptz NOT NULL DEFAULT (now()+interval '10 minutes')
);
CREATE INDEX telegram_quiz_expiry ON telegram_quizzes(valid_until);
-- migration: 0058_scan_automation
-- A change is a hint, never proof of coverage. Keep it outside the work
-- queue until it is stable so that it cannot block a manual request.
CREATE TABLE scan_automation (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991),
    enabled boolean NOT NULL DEFAULT true,
    debounce_seconds integer NOT NULL DEFAULT 60 CHECK (debounce_seconds BETWEEN 1 AND 3600),
    reconcile_seconds integer CHECK (reconcile_seconds BETWEEN 5 AND 86400),
    local_scans boolean NOT NULL DEFAULT true
);
INSERT INTO scan_automation DEFAULT VALUES;
ALTER TABLE scan_workers ADD COLUMN reconcile_seconds integer NOT NULL DEFAULT 0
    CHECK (reconcile_seconds BETWEEN 0 AND 86400);

-- The empty path requests a complete root check. A hash avoids the btree
-- size limit on deep multibyte paths. All path comparisons are bytewise.
CREATE TABLE scan_changes (
    root_id uuid NOT NULL REFERENCES library_roots ON DELETE CASCADE,
    path text NOT NULL COLLATE "C" CHECK (octet_length(path)<=4096),
    path_hash bytea NOT NULL,
    first_seen timestamptz NOT NULL DEFAULT statement_timestamp(),
    changed_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    not_before timestamptz,
    deferrals smallint NOT NULL DEFAULT 0 CHECK (deferrals BETWEEN 0 AND 3),
    PRIMARY KEY (root_id,path_hash),
    CHECK (path_hash=sha256(convert_to(path,'UTF8')))
);
ALTER TABLE scan_jobs
    ADD COLUMN local_paths text[] CHECK (local_paths IS NULL OR
        (automatic AND target_root_id IS NOT NULL AND cardinality(local_paths) BETWEEN 1 AND 64)),
    ADD COLUMN deferrals smallint NOT NULL DEFAULT 0 CHECK (deferrals BETWEEN 0 AND 3),
    ADD COLUMN reconciled_by uuid REFERENCES scan_jobs,
    DROP CONSTRAINT scan_jobs_state_check,
    ADD CONSTRAINT scan_jobs_state_check CHECK (
        state IN ('queued','running','retry_wait','succeeded','failed','cancel_requested','cancelled')
        OR (automatic AND state='deferred'));
ALTER TABLE scan_attempts DROP CONSTRAINT scan_attempts_outcome_check,
    ADD CONSTRAINT scan_attempts_outcome_check CHECK (
        outcome IN ('succeeded','failed','expired','cancelled','deferred'));
CREATE INDEX scan_jobs_unresolved_coverage ON scan_jobs(library_id,ended_at)
    WHERE automatic AND state='failed' AND error_code='COVERAGE_INTERRUPTED' AND reconciled_by IS NULL;

-- No filenames or absolute paths are exposed to status readers.
CREATE VIEW scan_change_status AS
    WITH hints AS (
        SELECT c.*,a.local_scans,greatest(c.not_before,
            c.changed_at+a.debounce_seconds*interval '1 second') AS ready_at
        FROM scan_changes c CROSS JOIN scan_automation a
    )
    SELECT root_id,count(*) AS pending_paths,min(first_seen) AS pending_since,
           max(changed_at) AS last_change_at,max(deferrals) AS deferrals,
           CASE WHEN local_scans THEN greatest(min(ready_at) FILTER (WHERE path<>''),
                                                max(ready_at) FILTER (WHERE path=''))
                ELSE max(ready_at) END AS next_check_at
    FROM hints GROUP BY root_id,local_scans;
CREATE VIEW scan_cleanup_status AS
    SELECT count(*) AS pending_runs,coalesce(sum(w.entries),0) AS pending_entries,
           min(j.ended_at) AS oldest_ended_at
    FROM scan_inventory_work w JOIN scan_jobs j USING(job_id)
    WHERE j.state IN ('succeeded','failed','cancelled','deferred');
-- migration: 0059_telegram_community
-- A missing community policy never opts an existing installation into enforcement.
-- This suspension belongs to a binding, not to users.disabled_at or a membership term.
ALTER TABLE telegram_settings ADD COLUMN community jsonb
    CHECK (jsonb_typeof(community)='object' AND octet_length(community::text)<=8192);
ALTER TABLE telegram_registrations
    ADD COLUMN community_verified_at timestamptz,
    ADD COLUMN community_checked_at timestamptz,
    ADD COLUMN community_next_at timestamptz,
    ADD COLUMN community_failed_at timestamptz,
    ADD COLUMN community_missing smallint NOT NULL DEFAULT 0 CHECK (community_missing BETWEEN 0 AND 3),
    ADD COLUMN community_frozen_at timestamptz,
    ADD COLUMN community_delete_at timestamptz,
    ADD CONSTRAINT community_freeze_has_cause CHECK (
        (community_frozen_at IS NULL)=(community_missing=0)
        AND (community_frozen_at IS NULL OR user_id IS NOT NULL)
        AND (community_delete_at IS NULL OR (community_verified_at IS NOT NULL
            AND community_frozen_at IS NOT NULL AND community_delete_at>community_frozen_at)));
CREATE INDEX telegram_community_due ON telegram_registrations(bot_id,community_next_at,flow_id)
    WHERE community_next_at IS NOT NULL;
CREATE INDEX telegram_community_frozen ON telegram_registrations(bot_id,community_delete_at)
    WHERE community_frozen_at IS NOT NULL;

CREATE OR REPLACE FUNCTION telegram_access_allowed(reader uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY INVOKER SET search_path=pg_catalog,public,pg_temp AS $$
    SELECT EXISTS (
        SELECT FROM telegram_settings t WHERE singleton AND (NOT t.enabled OR EXISTS (
            SELECT FROM telegram_registrations b WHERE b.user_id=reader AND b.bot_id=t.bot_id
                AND b.community_frozen_at IS NULL
        ))
    )
$$;

-- Never expose erase_reader_account directly to the API. Require a current policy,
-- the exact binding and due date, and a successful check *after* the deadline.
CREATE FUNCTION erase_departed_telegram_reader(binding uuid, observed_revision bigint, deadline timestamptz)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE
    subject uuid;
    bot bigint;
    days integer;
    required_mask integer;
BEGIN
    SELECT bot_id,(community->>'delete_after_days')::integer,
        CASE WHEN community#>>'{channel,enabled}'='true' THEN 1 ELSE 0 END
        + CASE WHEN community#>>'{group,enabled}'='true' THEN 2 ELSE 0 END
    INTO bot,days,required_mask FROM telegram_settings
    WHERE singleton AND enabled AND revision=observed_revision FOR SHARE;
    IF NOT FOUND OR days IS NULL OR days NOT BETWEEN 1 AND 90 OR required_mask=0 THEN RETURN false; END IF;
    SELECT u.user_id INTO subject FROM users u JOIN telegram_registrations b USING(user_id)
    WHERE b.flow_id=binding AND b.bot_id=bot AND NOT u.is_operator AND u.erased_at IS NULL
      AND u.disabled_at IS NULL FOR NO KEY UPDATE OF u;
    IF NOT FOUND THEN RETURN false; END IF;
    PERFORM 1 FROM telegram_registrations WHERE flow_id=binding AND user_id=subject
        AND bot_id=bot AND (community_missing & required_mask)<>0
        AND registered_at<=community_verified_at AND community_verified_at<=community_frozen_at
        AND community_delete_at=deadline AND deadline<=clock_timestamp()
        AND community_frozen_at+make_interval(hours=>days*24)<=deadline
        AND community_checked_at>=deadline AND community_failed_at IS NULL
        AND community_checked_at BETWEEN clock_timestamp()-interval '15 seconds' AND clock_timestamp()
        FOR UPDATE;
    IF NOT FOUND THEN RETURN false; END IF;
    UPDATE users SET closure_decided_at=clock_timestamp() WHERE user_id=subject;
    PERFORM erase_reader_account(subject);
    INSERT INTO account_events(subject,action,details)
        VALUES(subject,'telegram_departure_erased',jsonb_build_object('days',days));
    RETURN true;
END $$;
REVOKE ALL ON FUNCTION erase_departed_telegram_reader(uuid,bigint,timestamptz) FROM PUBLIC;
-- migration: 0060_abs_reader
-- ABS names an empty playlist's library explicitly. Native collections can
-- still span libraries and keep using the same ordered members and revision.
ALTER TABLE user_collections
    ADD COLUMN playlist_library_id uuid REFERENCES libraries ON DELETE SET NULL,
    ADD COLUMN description text CHECK (char_length(description) <= 2048),
    ADD COLUMN created_at timestamptz NOT NULL DEFAULT now(),
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();

CREATE FUNCTION stamp_collection_update() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.updated_at=clock_timestamp();
    RETURN NEW;
END $$;
CREATE TRIGGER collection_updated BEFORE UPDATE OF revision ON user_collections
    FOR EACH ROW EXECUTE FUNCTION stamp_collection_update();

-- Keep createdAt stable across edits, including edits through the native API.
ALTER TABLE user_bookmarks ADD COLUMN created_at timestamptz;
UPDATE user_bookmarks SET created_at=updated_at;
ALTER TABLE user_bookmarks ALTER COLUMN created_at SET DEFAULT now(),
    ALTER COLUMN created_at SET NOT NULL;

ALTER TABLE download_leases DROP CONSTRAINT download_leases_media_channel_check,
    ADD CONSTRAINT download_leases_media_channel_check CHECK (
        media_channel IN ('web','public_api','app','bound_app','audiobookshelf'));
-- migration: 0061_abs_listening
-- A reset must have a timestamp too, so a delayed offline session cannot
-- silently repopulate a position that the reader deliberately cleared.
ALTER TABLE user_progress ADD COLUMN started_at timestamptz;
UPDATE user_progress p SET started_at=least(p.last_confirmed_at,(
    SELECT min(e.committed_at) FROM playback_events e
    WHERE e.user_id=p.user_id AND e.item_id=p.item_id AND e.entry IS NOT NULL AND NOT e.hidden_from_history
)) WHERE p.position IS NOT NULL;
CREATE FUNCTION stamp_progress_history() RETURNS trigger LANGUAGE plpgsql
SET search_path=pg_catalog,public AS $$
BEGIN
    IF NEW.position IS NULL THEN
        NEW.started_at=NULL;
        NEW.last_confirmed_at=statement_timestamp();
    ELSIF TG_OP='INSERT' OR OLD.position IS NULL OR OLD.started_at IS NULL THEN
        NEW.started_at=statement_timestamp();
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER progress_history_stamp BEFORE INSERT OR UPDATE OF position ON user_progress
    FOR EACH ROW EXECUTE FUNCTION stamp_progress_history();

-- Seek to a position without sorting every track in a long audiobook.
CREATE INDEX media_tracks_by_offset ON media_tracks (version_id,offset_ms);
-- A series preference is separate from the native per-item hidden revision.
CREATE TABLE abs_hidden_series (
    user_id uuid NOT NULL REFERENCES users,
    entity_id uuid NOT NULL REFERENCES named_entities ON DELETE CASCADE,
    PRIMARY KEY (user_id,entity_id)
);
-- Store offline history separately from trusted playback events. Client clocks
-- and claimed listening time must never award membership points.
CREATE TABLE abs_local_sessions (
    user_id uuid NOT NULL REFERENCES users,
    local_id text NOT NULL CHECK (char_length(local_id) BETWEEN 1 AND 128),
    item_id uuid NOT NULL REFERENCES catalog_items,
    version_id uuid NOT NULL,
    started_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    start_ms bigint NOT NULL CHECK (start_ms >= 0),
    book_ms bigint NOT NULL CHECK (book_ms >= 0),
    listened_ms bigint NOT NULL CHECK (listened_ms >= 0),
    PRIMARY KEY (user_id,local_id),
    FOREIGN KEY (item_id,version_id) REFERENCES media_versions(item_id,version_id),
    CHECK (updated_at >= started_at)
);
CREATE INDEX abs_local_history ON abs_local_sessions(user_id,updated_at DESC,local_id);
CREATE FUNCTION erase_abs_listening() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
    DELETE FROM abs_hidden_series WHERE user_id=NEW.user_id;
    DELETE FROM abs_local_sessions WHERE user_id=NEW.user_id;
    RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION erase_abs_listening() FROM PUBLIC;
CREATE TRIGGER abs_listening_erasure AFTER UPDATE OF erased_at ON users
    FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
    EXECUTE FUNCTION erase_abs_listening();

ALTER TABLE user_completion ADD COLUMN finished_at timestamptz;
UPDATE user_completion c SET finished_at=p.last_confirmed_at FROM user_progress p
    WHERE c.completed AND c.user_id=p.user_id AND c.item_id=p.item_id;
CREATE FUNCTION stamp_book_completion() RETURNS trigger LANGUAGE plpgsql
SET search_path=pg_catalog,public AS $$
BEGIN
    NEW.finished_at=CASE WHEN NEW.completed THEN
         CASE WHEN TG_OP='UPDATE' AND OLD.completed THEN coalesce(OLD.finished_at,statement_timestamp())
              ELSE statement_timestamp() END END;
    RETURN NEW;
END $$;
CREATE TRIGGER completion_stamp BEFORE INSERT OR UPDATE OF completed ON user_completion
    FOR EACH ROW EXECUTE FUNCTION stamp_book_completion();

-- One authorized archive can occupy several per-book reservations. Nginx
-- reports its completion once; the observer releases all of them together.
ALTER TABLE download_transfers DROP CONSTRAINT download_transfers_pkey,
    ADD PRIMARY KEY (request_id,version_id);
-- migration: 0062_abs_devices
-- Never infer an installation for existing devices. An active ABS installation
-- belongs to one account and can be registered again after explicit revocation.
ALTER TABLE devices
    ADD COLUMN abs_installation bytea,
    ADD COLUMN abs_login_burst bytea,
    ADD CONSTRAINT abs_device_keys CHECK (
        (abs_installation IS NULL AND abs_login_burst IS NULL) OR
        (plugin_id IS NOT DISTINCT FROM 'audiobookshelf' AND
         num_nonnulls(abs_installation,abs_login_burst)=1 AND
         octet_length(coalesce(abs_installation,abs_login_burst))=32)
    );
CREATE UNIQUE INDEX devices_active_abs_installation ON devices(user_id,abs_installation)
    WHERE abs_installation IS NOT NULL AND revoked_at IS NULL;
-- migration: 0063_abs_shared_slot
-- A registration is a quota unit. An ABS login (including all its refreshes)
-- owns its own playback sessions, even when several logins share one slot.
CREATE TABLE abs_playback_logins (
    session_id uuid NOT NULL REFERENCES playback_sessions ON DELETE CASCADE,
    family_id uuid NOT NULL REFERENCES credential_families ON DELETE CASCADE,
    PRIMARY KEY(session_id,family_id)
);
CREATE INDEX abs_playback_by_login ON abs_playback_logins(family_id,session_id);

-- Capture the old device boundaries before consolidating. Older releases
-- allowed all live logins on that exact device to use its player tickets.
INSERT INTO abs_playback_logins(session_id,family_id)
    SELECT s.session_id,f.family_id
    FROM playback_sessions s JOIN devices d ON d.device_id=s.device_id AND d.user_id=s.user_id
    JOIN credential_families f ON f.device_id=d.device_id
    WHERE s.media_channel='audiobookshelf' AND NOT s.closed
      AND d.plugin_id='audiobookshelf' AND d.revoked_at IS NULL
      AND f.revoked_at IS NULL AND f.expires_at>statement_timestamp();

-- Retain one registration per account. Keep device history, closed plays,
-- receipts and credentials. Move open plays before the device revocation
-- trigger runs so upgrading never closes them or changes their tickets.
CREATE TEMP TABLE abs_slot_merges ON COMMIT DROP AS
    SELECT device_id,first_value(device_id) OVER (
        PARTITION BY user_id ORDER BY created_at DESC,device_id
    ) AS slot_id
    FROM devices WHERE plugin_id='audiobookshelf' AND abs_installation IS NULL
      AND revoked_at IS NULL;

UPDATE credential_families f SET device_id=m.slot_id
    FROM abs_slot_merges m WHERE f.device_id=m.device_id AND m.device_id<>m.slot_id
      AND f.revoked_at IS NULL;
UPDATE playback_sessions s SET device_id=m.slot_id
    FROM abs_slot_merges m WHERE s.device_id=m.device_id AND m.device_id<>m.slot_id
      AND s.media_channel='audiobookshelf' AND NOT s.closed;
UPDATE devices d SET revoked_at=clock_timestamp()
    FROM abs_slot_merges m WHERE d.device_id=m.device_id AND m.device_id<>m.slot_id;
UPDATE devices SET name='Audiobookshelf（共享名额）'
    WHERE plugin_id='audiobookshelf' AND abs_installation IS NULL
      AND revoked_at IS NULL AND name='Audiobookshelf';
CREATE UNIQUE INDEX devices_active_abs_shared ON devices(user_id)
    WHERE plugin_id='audiobookshelf' AND abs_installation IS NULL AND revoked_at IS NULL;

-- Requests for the same book can resume a reservation only within the same
-- login on a shared device. Native and identified devices retain one key.
ALTER TABLE download_leases
    ADD COLUMN abs_family_id uuid REFERENCES credential_families ON DELETE CASCADE,
    DROP CONSTRAINT download_leases_pkey,
    ADD UNIQUE NULLS NOT DISTINCT (user_id,device_id,version_id,abs_family_id);
ALTER TABLE download_transfers ADD COLUMN abs_family_id uuid;
CREATE OR REPLACE VIEW active_account_downloads AS
    SELECT user_id,device_id,version_id,abs_family_id FROM download_leases WHERE expires_at>statement_timestamp()
    UNION
    SELECT user_id,device_id,version_id,abs_family_id FROM download_transfers;

CREATE OR REPLACE FUNCTION expire_account_resources() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
    DELETE FROM account_exports WHERE export_id IN
        (SELECT export_id FROM account_exports WHERE expires_at<statement_timestamp() LIMIT 50 FOR UPDATE SKIP LOCKED);
    DELETE FROM download_leases WHERE ctid IN
        (SELECT l.ctid FROM download_leases l
         WHERE l.expires_at<statement_timestamp()
           AND NOT EXISTS (SELECT FROM download_transfers t
                           WHERE (t.user_id,t.device_id,t.version_id)=(l.user_id,l.device_id,l.version_id)
                             AND t.abs_family_id IS NOT DISTINCT FROM l.abs_family_id)
         LIMIT 100 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_events WHERE event_id IN
        (SELECT event_id FROM account_events WHERE occurred_at<statement_timestamp()-interval '180 days' LIMIT 200 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_tokens WHERE token_hash IN
        (SELECT token_hash FROM account_tokens WHERE expires_at<statement_timestamp() LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;
-- migration: 0064_web_setup
INSERT INTO administrator_initialization(singleton)
    SELECT true WHERE EXISTS (SELECT FROM users WHERE is_operator) ON CONFLICT DO NOTHING;
-- Share the same one-time row and transaction boundary as bootstrap-user.
-- The API role never receives INSERT or UPDATE on users.is_operator.
CREATE FUNCTION initialize_administrator(login_name text, encoded_password text, title text)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    administrator uuid;
BEGIN
    INSERT INTO administrator_initialization DEFAULT VALUES ON CONFLICT DO NOTHING;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    INSERT INTO users(username, password_hash, is_operator)
        VALUES (login_name, encoded_password, true) RETURNING user_id INTO administrator;
    IF title IS NOT NULL THEN
        UPDATE site_rules SET name = title, version = version + 1 WHERE singleton;
    END IF;
    INSERT INTO account_events(subject, action) VALUES (administrator, 'administrator_initialized');
    RETURN true;
END;
$$;
REVOKE ALL ON FUNCTION initialize_administrator(text,text,text) FROM PUBLIC;
-- migration: 0065_track_playback
-- NULL preserves the mode of legacy, direct-only and Audiobookshelf sessions.
-- Save at most the 32 advertised pairs, never a copy of the entire timeline.
ALTER TABLE playback_sessions ADD COLUMN playback_formats jsonb
    CHECK (jsonb_typeof(playback_formats)='array' AND jsonb_array_length(playback_formats)<=32);

-- Pre-0065 probes discarded the start times and stream counts. Re-probe
-- rejected AAC in MP4 on the next scan. Keep playback metadata and all
-- published media, versions, sessions and progress intact in the meantime.
DELETE FROM scan_file_cache c USING media_formats f
 WHERE (f.sha256,f.size_bytes)=(c.sha256,c.size_bytes)
   AND f.container='mp4' AND f.codec='aac' AND f.content_type IS NULL
   AND c.probe #>> '{Valid,stream}'=f.stream_index::text;
-- migration: 0066_skip_settings
-- A reader's rule belongs to the catalogue item, independent of its media
-- version and playback progress. Keep the revision even after a reset.
CREATE TABLE user_skip_settings (
    user_id uuid NOT NULL REFERENCES users,
    item_id uuid NOT NULL REFERENCES catalog_items,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision BETWEEN 0 AND 9007199254740991),
    intro_seconds smallint NOT NULL DEFAULT 0 CHECK (intro_seconds BETWEEN 0 AND 180),
    outro_seconds smallint NOT NULL DEFAULT 0 CHECK (outro_seconds BETWEEN 0 AND 180),
    PRIMARY KEY (user_id, item_id)
);
CREATE FUNCTION erase_skip_settings() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
    DELETE FROM user_skip_settings WHERE user_id=NEW.user_id;
    RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION erase_skip_settings() FROM PUBLIC;
CREATE TRIGGER skip_settings_erasure AFTER UPDATE OF erased_at ON users
    FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
    EXECUTE FUNCTION erase_skip_settings();
-- migration: 0067_track_favorites
-- Album favorites keep their original keys and dates. Reference the immutable
-- source track so the reader can still identify and remove an obsolete entry.
CREATE TABLE user_track_favorites (
    user_id uuid NOT NULL REFERENCES users,
    item_id uuid NOT NULL REFERENCES catalog_items,
    track_id uuid NOT NULL REFERENCES media_tracks,
    added_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, item_id, track_id)
);
CREATE INDEX user_track_favorites_page ON user_track_favorites(user_id, added_at DESC, track_id DESC);

CREATE FUNCTION erase_track_favorites() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
    DELETE FROM user_track_favorites WHERE user_id=NEW.user_id;
    RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION erase_track_favorites() FROM PUBLIC;
CREATE TRIGGER track_favorites_erasure AFTER UPDATE OF erased_at ON users
    FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
    EXECUTE FUNCTION erase_track_favorites();
-- migration: 0068_saved_listening_lists
-- Take one snapshot for the new clients. Legacy clients keep their own
-- collection and revision. Copy the full order, including temporarily hidden
-- books, so the usual read-time grant checks still apply to every member.
INSERT INTO user_collections (user_id, collection_id, name, item_ids, revision)
SELECT q.user_id, gen_random_uuid(), available.name, q.item_ids, 1
FROM user_collections q
CROSS JOIN LATERAL (
    WITH existing AS (
        SELECT name FROM user_collections WHERE user_id=q.user_id AND name IS NOT NULL
    )
    SELECT candidate.name
    FROM generate_series(1, (SELECT count(*) + 1 FROM existing)) AS n
    CROSS JOIN LATERAL (
        SELECT CASE WHEN n=1 THEN '待听' ELSE '待听 (' || n || ')' END AS name
    ) candidate
    WHERE NOT EXISTS (SELECT FROM existing WHERE name=candidate.name)
    ORDER BY n LIMIT 1
) available
WHERE q.name IS NULL AND cardinality(q.item_ids)>0
  AND NOT EXISTS (
      SELECT FROM user_collections c
      WHERE c.user_id=q.user_id AND c.name='待听' AND c.item_ids=q.item_ids
  );
-- migration: 0069_collection_tracks
-- Parallel slots retain the album for visibility and the original track for
-- edition checks. Whole-book lists keep the legacy NULL representation.
ALTER TABLE user_collections ADD COLUMN track_ids uuid[],
    ADD CONSTRAINT collection_track_slots CHECK (
        track_ids IS NULL OR (
            name IS NOT NULL AND cardinality(track_ids)=cardinality(item_ids)
            AND array_ndims(track_ids)=1 AND array_lower(track_ids,1)=1
            AND cardinality(array_remove(track_ids,NULL))>0
        )
    );
-- migration: 0070_telegram_portal
-- Keep the original login policy (enabled) independent of the poller. No
-- existing installation starts polling, freezes accounts or grants access
-- as a consequence of upgrading.
ALTER TABLE telegram_settings ADD COLUMN running boolean NOT NULL DEFAULT false,
    ADD COLUMN new_users_only boolean NOT NULL DEFAULT false;
UPDATE telegram_settings SET running=enabled;
ALTER TABLE telegram_settings ADD CONSTRAINT telegram_running_credentials
    CHECK ((NOT enabled OR running) AND (NOT running OR (token_ciphertext IS NOT NULL AND enabled_at IS NOT NULL)));

ALTER TABLE telegram_registrations
    ADD COLUMN announcements boolean NOT NULL DEFAULT false,
    ADD COLUMN expiry_series boolean NOT NULL DEFAULT false CHECK (NOT expiry_series OR expiry_opt_in),
    ADD COLUMN leaderboard boolean NOT NULL DEFAULT false,
    ADD COLUMN auto_renew_limit bigint CHECK (auto_renew_limit BETWEEN 1 AND 9007199254740991),
    ADD COLUMN auto_renew_after timestamptz,
    ADD CONSTRAINT telegram_consent_bound CHECK (user_id IS NOT NULL OR
        (NOT announcements AND NOT leaderboard AND auto_renew_limit IS NULL AND auto_renew_after IS NULL));
CREATE INDEX telegram_auto_renew_due ON telegram_registrations(auto_renew_after) WHERE auto_renew_limit IS NOT NULL;

-- Keep the registration requirement after an administrator unbinds a
-- reader. This table contains only users who registered under enforcement.
CREATE TABLE telegram_required_users (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE
);
CREATE FUNCTION telegram_binding_required(reader uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY INVOKER SET search_path=pg_catalog,public,pg_temp AS $$
    SELECT coalesce((SELECT t.enabled AND (NOT t.new_users_only OR EXISTS(
        SELECT FROM telegram_required_users m WHERE m.user_id=reader
    )) FROM telegram_settings t WHERE t.singleton),true)
$$;
REVOKE ALL ON FUNCTION telegram_binding_required(uuid) FROM PUBLIC;
CREATE OR REPLACE FUNCTION telegram_access_allowed(reader uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY INVOKER SET search_path=pg_catalog,public,pg_temp AS $$
    SELECT NOT telegram_binding_required(reader) OR EXISTS(
        SELECT FROM telegram_registrations b JOIN telegram_settings t USING(bot_id)
        WHERE t.singleton AND b.user_id=reader AND b.community_frozen_at IS NULL
    )
$$;

-- While grace runs, only bot actions are restricted. The site access check
-- and irreversible erasure procedure still require an actual suspension.
ALTER TABLE telegram_registrations DROP CONSTRAINT community_freeze_has_cause,
    ADD COLUMN community_grace_until timestamptz,
    ADD CONSTRAINT community_freeze_has_cause CHECK (
        num_nonnulls(community_frozen_at,community_grace_until)=CASE WHEN community_missing=0 THEN 0 ELSE 1 END
        AND (community_missing=0 OR user_id IS NOT NULL)
        AND (community_grace_until IS NULL OR community_verified_at IS NOT NULL)
        AND (community_delete_at IS NULL OR (community_verified_at IS NOT NULL
            AND community_frozen_at IS NOT NULL AND community_delete_at>community_frozen_at)));

-- Website-created credentials are a separate namespace from those copied
-- out of Telegram. They can bind a reader but cannot authenticate a login.
CREATE TABLE telegram_pair_codes (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    bot_id bigint NOT NULL,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash)=32),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp()+interval '10 minutes'
);
CREATE INDEX telegram_pair_expiry ON telegram_pair_codes(expires_at);
-- A Telegram password link has the same single-use semantics as a regular
-- recovery code, and loses its authority as soon as its binding disappears.
ALTER TABLE account_tokens ADD COLUMN telegram_flow uuid REFERENCES telegram_registrations(flow_id) ON DELETE CASCADE;
CREATE INDEX telegram_reset_binding ON account_tokens(telegram_flow) WHERE telegram_flow IS NOT NULL;

-- A grant is tied to this exact binding, not a name or a reusable chat id.
-- Check the live operator role on every action and before any delivery.
CREATE TABLE telegram_operators (
    flow_id uuid PRIMARY KEY REFERENCES telegram_registrations(flow_id) ON DELETE CASCADE,
    approved_at timestamptz NOT NULL DEFAULT statement_timestamp()
);

-- Only the pending prompt is persisted. Never store a chat transcript, a
-- search string, passwords, or an unredeemed code in a conversation.
CREATE TABLE telegram_vouchers (
    voucher_id uuid PRIMARY KEY,
    created_by uuid NOT NULL REFERENCES users,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash)=32),
    days integer NOT NULL CHECK (days BETWEEN 1 AND 3650),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    redeemed_at timestamptz,
    revoked_at timestamptz,
    CHECK (redeemed_at IS NULL OR revoked_at IS NULL)
);
CREATE INDEX telegram_vouchers_recent ON telegram_vouchers(created_at DESC);
CREATE TABLE telegram_inputs (
    flow_id uuid PRIMARY KEY REFERENCES telegram_registrations(flow_id) ON DELETE CASCADE,
    prompt_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    kind text NOT NULL CHECK (kind IN ('search','request','reply','voucher','redeem','reset','auto')),
    feedback_id uuid REFERENCES feedback ON DELETE CASCADE,
    feedback_revision bigint,
    voucher_id uuid REFERENCES telegram_vouchers,
    previous_expiry timestamptz,
    price bigint,
    valid_until timestamptz NOT NULL DEFAULT statement_timestamp()+interval '10 minutes',
    CHECK ((kind='reply')=(feedback_id IS NOT NULL AND feedback_revision IS NOT NULL)),
    CHECK ((kind='redeem')=(voucher_id IS NOT NULL AND previous_expiry IS NOT NULL)),
    CHECK ((kind='auto')=(price IS NOT NULL))
);
CREATE INDEX telegram_inputs_expiry ON telegram_inputs(valid_until);

CREATE FUNCTION revoke_telegram_credentials() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
    DELETE FROM telegram_pair_codes WHERE user_id=NEW.user_id;
    -- Privilege transitions require a fresh pairing. Old buttons, operator
    -- grants, schedules and password links all cascade with the old flow.
    IF OLD.is_operator IS DISTINCT FROM NEW.is_operator OR
       (NEW.is_operator AND NEW.disabled_at IS NOT NULL) THEN
        DELETE FROM telegram_registrations WHERE user_id=NEW.user_id;
    ELSIF NEW.disabled_at IS NOT NULL OR OLD.password_hash IS DISTINCT FROM NEW.password_hash THEN
        DELETE FROM account_tokens WHERE user_id=NEW.user_id AND telegram_flow IS NOT NULL;
        DELETE FROM telegram_inputs i USING telegram_registrations b
            WHERE i.flow_id=b.flow_id AND b.user_id=NEW.user_id;
    END IF;
    IF NEW.erased_at IS NOT NULL THEN
        DELETE FROM telegram_required_users WHERE user_id=NEW.user_id;
    END IF;
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION revoke_telegram_credentials() FROM PUBLIC;
CREATE TRIGGER revoke_telegram_credentials AFTER UPDATE OF password_hash,disabled_at,erased_at,is_operator ON users
    FOR EACH ROW EXECUTE FUNCTION revoke_telegram_credentials();

-- Sharing uses ordinary single-use invitations, with the default reader
-- group and a fixed reward agreed before the invitation was sent.
CREATE TABLE telegram_referrals (
    invite_id uuid PRIMARY KEY REFERENCES invitations,
    referrer uuid NOT NULL REFERENCES users,
    reward integer NOT NULL CHECK (reward BETWEEN 0 AND 1000000),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
CREATE INDEX telegram_referrals_recent ON telegram_referrals(referrer,created_at DESC);

-- Use the same ticket and inbox as the website and native clients.
ALTER TABLE feedback DROP CONSTRAINT feedback_category_check;
ALTER TABLE feedback ADD CONSTRAINT feedback_category_check
    CHECK (category IN ('playback','metadata','dispute','general','request'));
ALTER TABLE feedback DROP CONSTRAINT feedback_source_check;
ALTER TABLE feedback ADD CONSTRAINT feedback_source_check
    CHECK (source IN ('legacy','personal','detail','player','telegram'));
CREATE INDEX feedback_request_open ON feedback(user_id,created_at DESC)
    WHERE category='request' AND status<>'resolved';

-- Broadcasts keep a short-lived, operator-specific preview and an auditable
-- recipient count. Only opted-in bindings are eligible for delivery.
CREATE TABLE telegram_broadcasts (
    broadcast_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    actor uuid NOT NULL REFERENCES users,
    audience text NOT NULL CHECK (audience IN ('active','expiring','permanent')),
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 1500),
    revision bigint NOT NULL,
    recipients bigint NOT NULL CHECK (recipients>=0),
    audience_digest bytea NOT NULL CHECK (octet_length(audience_digest)=32),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    confirmed_at timestamptz
);
CREATE INDEX telegram_broadcasts_recent ON telegram_broadcasts(created_at DESC);

-- Queue references, not copies of reader messages. Removing a ticket, a
-- broadcast or a binding also removes its queued deliveries.
CREATE TABLE telegram_outbox (
    delivery_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    flow_id uuid NOT NULL REFERENCES telegram_registrations(flow_id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('operator','reader','broadcast','renewed','expiry','referral')),
    feedback_id uuid REFERENCES feedback ON DELETE CASCADE,
    feedback_revision bigint,
    broadcast_id uuid REFERENCES telegram_broadcasts ON DELETE CASCADE,
    renewed_until timestamptz,
    referral_id uuid REFERENCES telegram_referrals(invite_id),
    reminder_for timestamptz,
    reminder_day integer CHECK (reminder_day BETWEEN -1 AND 30),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    due_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    attempts smallint NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 6),
    state text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','sending','sent','failed','skipped')),
    error_code text CHECK (error_code ~ '^[a-z_]{1,40}$'),
    CHECK ((kind IN ('operator','reader'))=(feedback_id IS NOT NULL AND feedback_revision IS NOT NULL)),
    CHECK ((kind='broadcast')=(broadcast_id IS NOT NULL)),
    CHECK ((kind='renewed')=(renewed_until IS NOT NULL)),
    CHECK ((kind='referral')=(referral_id IS NOT NULL)),
    CHECK ((kind='expiry')=(reminder_for IS NOT NULL AND reminder_day IS NOT NULL)),
    UNIQUE (flow_id,referral_id),
    UNIQUE (flow_id,reminder_for,reminder_day),
    UNIQUE (flow_id,feedback_id,feedback_revision),
    UNIQUE (flow_id,broadcast_id),
    UNIQUE (flow_id,renewed_until)
);
CREATE INDEX telegram_delivery_due ON telegram_outbox(due_at,delivery_id) WHERE state IN ('queued','sending');
CREATE INDEX telegram_outbox_feedback ON telegram_outbox(feedback_id);
CREATE INDEX telegram_outbox_broadcast ON telegram_outbox(broadcast_id);
CREATE INDEX telegram_outbox_retention ON telegram_outbox(created_at);
-- migration: 0071_membership_codes
-- A batch carries the issuance policy for both kinds. Registration and
-- renewal have separate token indexes, payloads and redemption paths.
ALTER TABLE invite_batches
    ADD COLUMN kind text NOT NULL DEFAULT 'invite' CHECK (kind IN ('invite','renewal')),
    ADD COLUMN redeem_until timestamptz,
    ADD COLUMN max_uses integer NOT NULL DEFAULT 1 CHECK (max_uses BETWEEN 1 AND 10000),
    ADD COLUMN per_user_limit integer NOT NULL DEFAULT 1 CHECK (per_user_limit BETWEEN 1 AND max_uses),
    ADD COLUMN designated_username text CHECK (length(designated_username) BETWEEN 1 AND 128),
    ADD COLUMN target_user_id uuid REFERENCES users,
    ADD CONSTRAINT batch_purpose CHECK (CASE WHEN kind='invite'
        THEN target_user_id IS NULL AND per_user_limit=1
        ELSE group_id IS NULL AND library_id IS NULL AND designated_username IS NULL END);

ALTER TABLE invitations DROP CONSTRAINT invitations_max_uses_check,
    ADD CONSTRAINT invitations_max_uses_check CHECK (max_uses BETWEEN 1 AND 10000),
    ADD COLUMN disabled_at timestamptz,
    ADD COLUMN removed_at timestamptz,
    ADD COLUMN revision bigint NOT NULL DEFAULT 1,
    ADD CONSTRAINT only_remove_unused CHECK (removed_at IS NULL OR (uses=0 AND revoked_at IS NOT NULL));

-- Preserve the original view's column order and the three legacy statuses.
CREATE OR REPLACE VIEW invite_state WITH (security_invoker=true) AS
SELECT i.invite_id,i.token_hash,i.created_by,i.created_at,i.legacy_until,i.library_id,
    i.can_download,i.max_uses,i.uses,i.revoked_at,i.membership_days,i.group_id,i.batch_id,i.position,
    CASE WHEN uses>=max_uses THEN 'used'
         WHEN revoked_at IS NOT NULL OR disabled_at IS NOT NULL OR legacy_until<=statement_timestamp() THEN 'revoked'
         ELSE 'active' END AS status
FROM invitations i WHERE removed_at IS NULL;

-- Existing R- codes retain their hashes, their deadlines and their original
-- single-use restriction. The old random secrets cannot be reconstructed.
ALTER TABLE telegram_vouchers RENAME TO renewal_codes;
ALTER INDEX telegram_vouchers_recent RENAME TO renewal_codes_recent;
ALTER TABLE renewal_codes ALTER COLUMN days DROP NOT NULL, ALTER COLUMN expires_at DROP NOT NULL,
    ADD COLUMN batch_id uuid REFERENCES invite_batches,
    ADD COLUMN position bigint NOT NULL DEFAULT 1 CHECK(position>0),
    ADD COLUMN uses integer NOT NULL DEFAULT 0,
    ADD COLUMN max_uses integer NOT NULL DEFAULT 1 CHECK (max_uses BETWEEN 1 AND 10000),
    ADD COLUMN disabled_at timestamptz,
    ADD COLUMN removed_at timestamptz,
    ADD COLUMN revision bigint NOT NULL DEFAULT 1,
    ADD CONSTRAINT renewal_code_limit CHECK (uses BETWEEN 0 AND max_uses),
    ADD CONSTRAINT only_remove_unused CHECK (removed_at IS NULL OR (uses=0 AND revoked_at IS NOT NULL)),
    ADD UNIQUE(batch_id,position);
INSERT INTO invite_batches(batch_id,created_by,created_at,note,quantity,generated,membership_days,kind,redeem_until)
    SELECT voucher_id,created_by,created_at,'Telegram 历史续期码',1,1,days,'renewal',expires_at FROM renewal_codes;
UPDATE renewal_codes SET batch_id=voucher_id, uses=CASE WHEN redeemed_at IS NULL THEN 0 ELSE 1 END;
ALTER TABLE renewal_codes ALTER COLUMN batch_id SET NOT NULL;

CREATE TABLE renewal_redemptions (
    redemption_id uuid PRIMARY KEY,
    voucher_id uuid NOT NULL REFERENCES renewal_codes,
    user_id uuid NOT NULL REFERENCES users,
    source text NOT NULL CHECK (source IN ('web','telegram')),
    previous_expiry timestamptz,
    membership_expires_at timestamptz,
    redeemed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX renewals_by_code ON renewal_redemptions(voucher_id,user_id,redeemed_at DESC);
CREATE INDEX renewals_by_reader ON renewal_redemptions(user_id,redeemed_at DESC);
INSERT INTO renewal_redemptions(redemption_id,voucher_id,user_id,source,membership_expires_at,redeemed_at)
    SELECT v.voucher_id,v.voucher_id,e.user_id,'telegram',e.membership_expires_at,v.redeemed_at
    FROM renewal_codes v JOIN membership_point_events e ON e.idempotency_key=v.voucher_id AND e.kind='extend'
    WHERE v.redeemed_at IS NOT NULL AND e.actor=v.created_by
    ON CONFLICT DO NOTHING;

-- There can only be one pending web preview per account. Store a reference
-- rather than a raw code. Telegram previews stay in the bound chat prompt.
CREATE TABLE renewal_previews (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    preview_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    voucher_id uuid NOT NULL REFERENCES renewal_codes,
    revision bigint NOT NULL,
    previous_expiry timestamptz NOT NULL,
    valid_until timestamptz NOT NULL DEFAULT clock_timestamp()+interval '5 minutes'
);
ALTER TABLE telegram_inputs ADD COLUMN voucher_revision bigint NOT NULL DEFAULT 1;

CREATE VIEW membership_codes WITH (security_invoker=true) AS
SELECT c.*,b.kind,b.note,b.group_id,b.library_id,b.per_user_limit,b.designated_username,b.target_user_id,
       b.quantity,b.generated,b.created_at AS batch_created_at,b.cancelled_at,
       CASE WHEN c.uses>=c.max_uses THEN 'used'
            WHEN c.revoked_at IS NOT NULL THEN 'revoked'
            WHEN c.expires_at<=statement_timestamp() THEN 'expired'
            WHEN c.disabled_at IS NOT NULL THEN 'disabled'
            ELSE 'active' END AS status
FROM (
    SELECT i.invite_id AS code_id,i.batch_id,i.position,i.created_by,i.created_at,i.token_hash,
           i.membership_days,i.legacy_until AS expires_at,i.uses,i.max_uses,i.revoked_at,i.disabled_at,i.revision
    FROM invitations i WHERE i.removed_at IS NULL
    UNION ALL
    SELECT v.voucher_id,v.batch_id,v.position,v.created_by,v.created_at,v.token_hash,
           v.days,v.expires_at,v.uses,v.max_uses,v.revoked_at,v.disabled_at,v.revision
    FROM renewal_codes v WHERE v.removed_at IS NULL
) c JOIN invite_batches b ON b.batch_id=c.batch_id;
-- migration: 0072_site_messages
-- Freeze the audience at send time. Keep a single copy of the text and
-- separate read/dismissal state for each account, including after recall.
CREATE TABLE site_messages (
    message_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    sender_id uuid NOT NULL REFERENCES users,
    idempotency_key uuid NOT NULL,
    snapshot text NOT NULL CHECK (snapshot ~ '^[a-f0-9]{64}$'),
    title text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
    body text NOT NULL CHECK (char_length(btrim(body)) BETWEEN 1 AND 4000),
    audience text NOT NULL CHECK (audience IN ('all','groups','users')),
    target_ids uuid[] NOT NULL,
    recipient_count bigint NOT NULL CHECK (recipient_count > 0),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    recalled_at timestamptz,
    recalled_by uuid REFERENCES users,
    CHECK ((recalled_at IS NULL) = (recalled_by IS NULL)),
    CHECK ((audience = 'all') = (cardinality(target_ids) = 0)),
    UNIQUE (sender_id, idempotency_key)
);
CREATE INDEX site_messages_history ON site_messages (created_at DESC, message_id DESC);

CREATE TABLE site_message_recipients (
    message_id uuid NOT NULL REFERENCES site_messages ON DELETE CASCADE,
    user_id uuid REFERENCES users,
    read_at timestamptz,
    dismissed boolean NOT NULL DEFAULT false,
    UNIQUE (message_id, user_id),
    CHECK (user_id IS NOT NULL OR dismissed)
);
CREATE INDEX site_message_inbox ON site_message_recipients (user_id, message_id);
CREATE INDEX site_message_reads ON site_message_recipients (message_id) WHERE read_at IS NOT NULL;

-- A per-user cursor spans both sources. Keep dismissed rows as pagination
-- anchors, but never include the text or any other recipient in the view.
CREATE VIEW account_inbox WITH (security_invoker = true) AS
    SELECT notification_id, user_id, created_at, read_at, dismissed,
           feedback_id, feedback_revision, status, NULL::text AS title
    FROM feedback_notifications
    UNION ALL
    SELECT message_id, user_id, created_at, read_at, dismissed OR recalled_at IS NOT NULL,
           NULL::uuid, NULL::bigint, NULL::text, title
    FROM site_message_recipients JOIN site_messages USING (message_id);

-- Preserve aggregate read counts without retaining an erased account's
-- delivery history or its identity in a manually selected audience.
CREATE FUNCTION forget_site_messages() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    UPDATE site_messages m SET target_ids=array_replace(target_ids,NEW.user_id,NULL::uuid)
    WHERE m.audience='users' AND m.message_id IN
        (SELECT message_id FROM site_message_recipients WHERE user_id=NEW.user_id);
    UPDATE site_message_recipients SET user_id=NULL,dismissed=true
    WHERE user_id=NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION forget_site_messages() FROM PUBLIC;
CREATE TRIGGER erase_site_messages AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION forget_site_messages();
-- migration: 0073_remove_site_message_history
-- Keep the original id and timestamps as pagination anchors and the unique
-- send key to prevent a delayed retry from delivering a deleted message again.
ALTER TABLE site_messages
    ADD COLUMN removed_at timestamptz,
    ALTER COLUMN title DROP NOT NULL,
    ALTER COLUMN body DROP NOT NULL,
    ALTER COLUMN target_ids DROP NOT NULL,
    ADD CONSTRAINT site_message_removal CHECK (
        (removed_at IS NULL AND title IS NOT NULL AND body IS NOT NULL AND target_ids IS NOT NULL)
        OR
        (removed_at IS NOT NULL AND recalled_at IS NOT NULL
            AND title IS NULL AND body IS NULL AND target_ids IS NULL)
    );

-- The API can remove a record without permission to edit a sent message.
CREATE FUNCTION clear_removed_site_message() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    NEW.title := NULL;
    NEW.body := NULL;
    NEW.target_ids := NULL;
    RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION clear_removed_site_message() FROM PUBLIC;
CREATE TRIGGER clear_removed_site_message BEFORE UPDATE OF removed_at ON site_messages
FOR EACH ROW WHEN (OLD.removed_at IS NULL AND NEW.removed_at IS NOT NULL)
EXECUTE FUNCTION clear_removed_site_message();
-- migration: 0074_site_messages_for_new_users
-- The original setting belongs to the send receipt. An administrator may
-- separately change future delivery without changing an idempotent retry.
ALTER TABLE site_messages
    ADD COLUMN future_users_at_send boolean NOT NULL DEFAULT false,
    ADD COLUMN include_future_users boolean NOT NULL DEFAULT false,
    ADD COLUMN future_users_revision bigint NOT NULL DEFAULT 1 CHECK (future_users_revision > 0),
    ADD CONSTRAINT site_message_future_audience CHECK (
        audience='all' OR (NOT future_users_at_send AND NOT include_future_users)
    );
CREATE INDEX site_messages_for_signup ON site_messages (message_id)
    WHERE include_future_users AND recalled_at IS NULL AND removed_at IS NULL;

-- Serialise publication with registration. Registrations share the lock, so
-- they can run concurrently. The next statement sees any just-committed send.
-- Row locks order delivery with a concurrent recall or change of the setting.
CREATE FUNCTION deliver_site_messages_on_signup() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    PERFORM pg_advisory_xact_lock_shared(6064872074);
    INSERT INTO site_message_recipients (message_id,user_id)
        SELECT m.message_id,NEW.user_id FROM site_messages m
        WHERE m.include_future_users AND m.audience='all'
            AND m.recalled_at IS NULL AND m.removed_at IS NULL
        ORDER BY m.message_id FOR SHARE OF m
        ON CONFLICT (message_id,user_id) DO NOTHING;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION deliver_site_messages_on_signup() FROM PUBLIC;
CREATE TRIGGER deliver_site_messages_on_signup AFTER INSERT ON users
FOR EACH ROW WHEN (NEW.disabled_at IS NULL AND NEW.erased_at IS NULL)
EXECUTE FUNCTION deliver_site_messages_on_signup();
-- migration: 0075_telegram_reader_notifications
-- The old false default was not an explicit refusal. Resolve each choice
-- independently and keep a reader's opt-out across unlink/relink and audit
-- retention. Nothing here subscribes drafts, operators, or paid renewals.
CREATE TABLE telegram_notification_opt_outs (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    expiry boolean NOT NULL,
    announcements boolean NOT NULL,
    CHECK (expiry OR announcements)
);
REVOKE ALL ON telegram_notification_opt_outs FROM PUBLIC;

-- Don't race a preference update or a binding while copying the old state.
LOCK TABLE telegram_registrations IN SHARE ROW EXCLUSIVE MODE;
WITH latest AS (
    SELECT DISTINCT ON (subject,action) subject,action,details->>'enabled' AS enabled
    FROM account_events
    WHERE subject IS NOT NULL AND action IN ('telegram_expiry_subscription','telegram_announcements')
    ORDER BY subject,action,event_id DESC
)
INSERT INTO telegram_notification_opt_outs(user_id,expiry,announcements)
SELECT subject,bool_or(action='telegram_expiry_subscription'),bool_or(action='telegram_announcements')
FROM latest JOIN users u ON u.user_id=subject
WHERE enabled='false' AND u.erased_at IS NULL
GROUP BY subject;

-- Never change an explicitly configured preference, even if the other
-- notification kind was never touched. Preserve older bindings where the
-- 180-day audit history may no longer contain a previous unsubscribe.
UPDATE telegram_registrations b SET
    expiry_opt_in=b.expiry_opt_in OR NOT EXISTS (
        SELECT FROM account_events WHERE subject=b.user_id AND action='telegram_expiry_subscription'
    ),
    announcements=b.announcements OR NOT EXISTS (
        SELECT FROM account_events WHERE subject=b.user_id AND action='telegram_announcements'
    )
FROM users u
WHERE u.user_id=b.user_id AND NOT u.is_operator AND u.erased_at IS NULL AND u.disabled_at IS NULL
    AND b.registered_at>=statement_timestamp()-interval '180 days'
    AND (NOT b.expiry_opt_in OR NOT b.announcements);

-- Private bot drafts and website-issued pairing links complete by UPDATE
-- and INSERT respectively. Initialize once at the binding boundary only.
CREATE FUNCTION telegram_notification_defaults() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
    IF TG_OP='INSERT' OR OLD.user_id IS DISTINCT FROM NEW.user_id THEN
        SELECT NOT coalesce(o.expiry,false),NOT coalesce(o.announcements,false)
        INTO NEW.expiry_opt_in,NEW.announcements
        FROM users u LEFT JOIN telegram_notification_opt_outs o USING(user_id)
        WHERE u.user_id=NEW.user_id AND NOT u.is_operator AND u.erased_at IS NULL;
        IF NOT FOUND THEN
            NEW.expiry_opt_in:=false;
            NEW.announcements:=false;
        END IF;
    ELSIF OLD.expiry_opt_in IS DISTINCT FROM NEW.expiry_opt_in
       OR OLD.announcements IS DISTINCT FROM NEW.announcements THEN
        IF NEW.expiry_opt_in AND NEW.announcements THEN
            DELETE FROM telegram_notification_opt_outs WHERE user_id=NEW.user_id;
        ELSE
            INSERT INTO telegram_notification_opt_outs(user_id,expiry,announcements)
            VALUES(NEW.user_id,NOT NEW.expiry_opt_in,NOT NEW.announcements)
            ON CONFLICT(user_id) DO UPDATE SET expiry=excluded.expiry,announcements=excluded.announcements;
        END IF;
    END IF;
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION telegram_notification_defaults() FROM PUBLIC;
CREATE TRIGGER telegram_notification_defaults
    BEFORE INSERT OR UPDATE OF user_id,expiry_opt_in,announcements ON telegram_registrations
    FOR EACH ROW WHEN (NEW.user_id IS NOT NULL) EXECUTE FUNCTION telegram_notification_defaults();

CREATE OR REPLACE FUNCTION erase_telegram_registration() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
    DELETE FROM telegram_registrations WHERE user_id=NEW.user_id;
    DELETE FROM telegram_notification_opt_outs WHERE user_id=NEW.user_id;
    RETURN NEW;
END
$$;
