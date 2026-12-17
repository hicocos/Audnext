-- Return only the libraries affected by the selected issue. Counts may
-- overlap across issues, so never sum them into a single "broken books" count.
SELECT jsonb_build_object('library_id', l.library_id, 'name', l.name, 'count', affected.n)
FROM library_grants g JOIN libraries l USING (library_id)
CROSS JOIN LATERAL (
    SELECT CASE
        WHEN $2 = 'unbound' THEN (NOT EXISTS (
            SELECT FROM library_roots r WHERE r.library_id = l.library_id AND r.detached_at IS NULL
        ))::int
        WHEN $2 = 'waiting' THEN (
            SELECT count(*) FROM library_roots r JOIN scan_change_status c USING(root_id)
            WHERE r.library_id=l.library_id AND r.detached_at IS NULL
        )
        WHEN $2 IN ('interrupted', 'offline') THEN (
            SELECT count(*) FROM library_roots r WHERE r.library_id = l.library_id AND r.detached_at IS NULL
              AND CASE WHEN $2 = 'offline' THEN r.availability = 'offline' ELSE r.scan_coverage = 'interrupted' END
        )
        WHEN $2 = 'unrecorded' THEN (
            SELECT count(*) FROM catalog_items i WHERE i.library_id = l.library_id AND NOT i.hidden
              AND NOT EXISTS (SELECT FROM media_tracks t WHERE t.version_id = i.version_id)
        )
        WHEN $2 = 'ready' THEN (
            SELECT count(*) FROM catalog_items i
            LEFT JOIN scan_locations s USING (item_id) LEFT JOIN library_roots r USING (root_id)
            JOIN media_version_snapshot_states snap ON snap.version_id = i.version_id
            WHERE i.library_id = l.library_id AND i.publication = 'draft' AND snap.state = 'installed'
              AND (i.snapshot_only OR (s.state = 'available' AND r.availability = 'online'))
        )
    END AS n OFFSET 0
) affected
WHERE g.user_id = $1 AND g.can_manage AND ($3::uuid IS NULL OR l.library_id > $3)
  AND affected.n > 0
ORDER BY l.library_id LIMIT 50
