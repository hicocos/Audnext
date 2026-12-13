-- Both callers supply an authorized visible(item_id) set and a limit ($3).
-- Every edition outside this prefix sorts after all included candidates.
-- Reject reissues, collapse same-time ties and use the fast result only
-- when it fills the shelf. Sparse scopes need the complete fallback.
latest_versions AS MATERIALIZED (
    SELECT item_id,created_at FROM media_versions
    ORDER BY created_at DESC,item_id LIMIT $3*16
), first_dates AS MATERIALIZED (
    SELECT DISTINCT m.item_id,m.created_at AS first_media_version_at
    FROM latest_versions m JOIN visible v USING(item_id)
    WHERE NOT EXISTS (
        SELECT FROM media_versions earlier
        WHERE earlier.item_id=m.item_id AND earlier.created_at<m.created_at
    )
    ORDER BY first_media_version_at DESC,m.item_id LIMIT $3
), complete_page AS MATERIALIZED (
    SELECT count(*)=$3 AS enough FROM first_dates
), recent_page AS MATERIALIZED (
    SELECT * FROM first_dates WHERE (SELECT enough FROM complete_page)
    UNION ALL
    SELECT * FROM (
        SELECT v.item_id,min(m.created_at) AS first_media_version_at
        FROM visible v LEFT JOIN media_versions m USING(item_id)
        GROUP BY v.item_id ORDER BY first_media_version_at DESC NULLS LAST,v.item_id LIMIT $3
    ) full_catalog WHERE NOT (SELECT enough FROM complete_page)
)
