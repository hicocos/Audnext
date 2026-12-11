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
