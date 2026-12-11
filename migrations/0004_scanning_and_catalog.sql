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
