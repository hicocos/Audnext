-- Calendar days in the viewer's time zone. The previous window ends at the
-- same local time. Each period is grouped separately, including distinct totals.
-- $4 is set by the route. $5 is true only for a recently validated zone.
WITH validated AS MATERIALIZED (
    SELECT $2::text AS name WHERE $5::bool
    UNION ALL
    SELECT name FROM pg_timezone_names WHERE NOT $5 AND name = $2
    LIMIT 1
), clock AS MATERIALIZED (
    SELECT name AS zone, statement_timestamp() AS ts, statement_timestamp() AT TIME ZONE name AS local_time
    FROM validated
), calendar AS (
    SELECT *, local_time::date - ($3::int - 1) AS first_day FROM clock
), bounds AS (
    SELECT *, first_day::timestamp AT TIME ZONE zone AS start_at,
        (first_day - $3)::timestamp AT TIME ZONE zone AS previous_start,
        (local_time - make_interval(days => $3)) AT TIME ZONE zone AS previous_end
    FROM calendar
), events AS (
    SELECT e.user_id, e.item_id, e.committed_at < b.start_at AS prior,
        CASE WHEN $3 = 1 THEN extract(hour FROM e.committed_at AT TIME ZONE zone)::int
             ELSE (e.committed_at AT TIME ZONE zone)::date - first_day
                  + CASE WHEN e.committed_at < b.start_at THEN $3 ELSE 0 END END AS bucket,
        sum(e.listened_ms) AS ms
    FROM bounds b JOIN playback_events e
        ON e.committed_at >= b.previous_start AND e.committed_at <= b.ts
        AND (e.committed_at >= b.start_at OR e.committed_at <= b.previous_end)
    JOIN catalog_items i USING (item_id)
    JOIN library_grants g ON g.library_id = i.library_id AND g.user_id = $1
    WHERE e.entry IS NOT NULL
      AND (($4::bool AND e.user_id = $1 AND g.can_read AND NOT i.hidden)
           OR (NOT $4 AND g.can_manage))
    GROUP BY e.user_id, e.item_id, prior, bucket
), stats AS (
    SELECT prior, bucket, count(DISTINCT user_id) AS listeners, count(DISTINCT item_id) AS books,
           sum(ms) AS listened_ms
    FROM events GROUP BY GROUPING SETS ((prior, bucket), (prior))
), slots AS (
    -- Slot -1 is the distinct total (NULL grouping key). Include both periods
    -- even without activity. Slot n compares the same local hour or day offset.
    SELECT p.prior, n,
        CASE WHEN $3 = 1 THEN lpad(n::text, 2, '0') || ':00'
             ELSE to_char(b.first_day + n - CASE WHEN p.prior THEN $3 ELSE 0 END, 'MM/DD') END AS label,
        jsonb_build_object('listeners', coalesce(s.listeners, 0), 'books', coalesce(s.books, 0),
                           'listened_ms', coalesce(s.listened_ms, 0)) AS counts
    FROM bounds b CROSS JOIN (VALUES(false),(true)) AS p(prior)
    CROSS JOIN LATERAL generate_series(-1,
        CASE WHEN $3 = 1 THEN extract(hour FROM b.local_time)::int ELSE $3 - 1 END) n
    LEFT JOIN stats s ON s.prior = p.prior AND coalesce(s.bucket, -1) = n
), series AS (
    SELECT prior, jsonb_agg(counts || jsonb_build_object('label',label) ORDER BY n) AS points
    FROM slots WHERE n >= 0 GROUP BY prior
), ranking AS (
    SELECT item_id, sum(ms) AS listened_ms, count(DISTINCT user_id) AS listeners
    FROM events WHERE NOT prior GROUP BY item_id ORDER BY listened_ms DESC, listeners DESC, item_id LIMIT 5
)
SELECT jsonb_build_object(
    'as_of', ts, 'days', $3, 'time_zone', $2,
    'start_date', first_day, 'previous_as_of', previous_end,
    'previous', (SELECT counts FROM slots WHERE prior AND n = -1),
    'totals', (SELECT counts FROM slots WHERE NOT prior AND n = -1),
    'series', (SELECT points FROM series WHERE NOT prior),
    'previous_series', (SELECT points FROM series WHERE prior),
    'top', coalesce((
        SELECT jsonb_agg(to_jsonb(r) || jsonb_build_object('title', i.title, 'library_id', i.library_id)
                         ORDER BY r.listened_ms DESC, r.listeners DESC, r.item_id)
        FROM ranking r JOIN catalog_items i USING (item_id)
    ), '[]')
)
FROM bounds
