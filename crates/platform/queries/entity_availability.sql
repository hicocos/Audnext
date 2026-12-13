-- Count all links of each candidate together so the snapshot exception set
-- is not rebuilt per author. A sparse filter has a prefix budget ($8) of zero.
, prefix AS MATERIALIZED (
    SELECT entity_id,name FROM candidates ORDER BY name COLLATE "C",entity_id LIMIT $8
), selected AS MATERIALIZED (
    SELECT e.entity_id,e.name,count(*) AS item_count
    FROM prefix e JOIN item_entities a USING(entity_id) JOIN eligible USING(item_id)
    GROUP BY e.entity_id,e.name
), enough AS MATERIALIZED (
    SELECT count(*) >= $4 OR (SELECT count(*) FROM prefix) < $8 AS ready FROM selected
), result AS (
    SELECT * FROM selected WHERE (SELECT ready FROM enough)
    UNION ALL
    -- Keep the authorization and state checks together in the fallback.
    SELECT e.entity_id,e.name,count(*) AS item_count
    FROM candidates e JOIN item_entities a USING(entity_id)
    JOIN (SELECT * FROM eligible OFFSET 0) books USING(item_id)
    WHERE NOT (SELECT ready FROM enough)
    GROUP BY e.entity_id,e.name
)
SELECT * FROM result ORDER BY name COLLATE "C",entity_id LIMIT $4
