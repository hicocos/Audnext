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
