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
