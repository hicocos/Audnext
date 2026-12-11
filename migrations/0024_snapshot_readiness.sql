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
