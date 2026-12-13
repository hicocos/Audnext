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
