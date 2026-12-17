-- A selected page or a detail request already has a small set of version
-- IDs. Avoid repeating a whole-catalog aggregation for each of those IDs.
-- With no exceptions the two uncorrelated probes run once per statement.
-- Keep priority and empty-version semantics aligned with migration 0050.
LEFT JOIN media_source_versions src ON src.version_id=i.version_id
LEFT JOIN LATERAL (
    SELECT CASE
        WHEN i.version_id IS NULL THEN NULL
        WHEN src.version_id IS NOT NULL THEN CASE WHEN src.unavailable THEN 'faulted' ELSE 'installed' END
        WHEN NOT EXISTS (SELECT FROM version_snapshot_faults)
         AND NOT EXISTS (SELECT FROM media_contents WHERE snapshot_installed IS NOT TRUE)
        THEN 'installed'
        ELSE (
            SELECT CASE
                WHEN bool_or(EXISTS (
                    SELECT FROM version_snapshot_faults f
                    WHERE f.sha256=t.sha256 AND f.size_bytes=t.size_bytes
                )) THEN 'faulted'
                WHEN bool_or(c.snapshot_installed IS FALSE) THEN 'uninstalled'
                WHEN bool_or(c.snapshot_installed IS NULL) THEN 'unknown'
                ELSE 'installed'
            END
            FROM media_tracks t JOIN media_contents c USING(sha256,size_bytes)
            WHERE t.version_id=i.version_id
        )
    END AS state
    -- Compute this only once for a book even when several CASE arms use it.
    OFFSET 0
) snapshot ON true
