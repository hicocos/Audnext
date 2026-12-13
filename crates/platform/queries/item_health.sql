    LEFT JOIN scan_locations l ON l.item_id=i.item_id
    LEFT JOIN library_roots r ON r.root_id=l.root_id
    CROSS JOIN LATERAL (
        SELECT CASE WHEN NOT i.snapshot_only AND l.item_id IS NULL THEN NULL
                    WHEN snapshot.state='faulted' THEN 'playback_unavailable'
                    WHEN i.snapshot_only AND snapshot.state='installed' THEN 'available'
                    WHEN NOT i.snapshot_only AND r.availability<>'online' THEN 'root_offline'
                    WHEN l.state='missing' THEN 'missing'
                    WHEN l.state='invalid' THEN 'invalid'
                    WHEN l.state='pending' OR snapshot.state='uninstalled' THEN 'processing'
                    WHEN snapshot.state='unknown' THEN 'snapshot_unverified'
                    WHEN l.state='available' AND snapshot.state='installed' THEN 'available'
                    ELSE 'unavailable' END AS reason
    ) health
    CROSS JOIN LATERAL (
        SELECT CASE WHEN health.reason='available' THEN 'available'
                    WHEN health.reason IN ('processing','snapshot_unverified') THEN 'processing'
                    ELSE 'unavailable' END AS availability
    ) status
