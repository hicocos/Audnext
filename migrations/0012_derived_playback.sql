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
