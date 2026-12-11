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
