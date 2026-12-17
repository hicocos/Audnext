-- Executed under the same queue lock as manual submissions and claims.
-- Select one root per library and never give a sleeping change a queue slot.
WITH RECURSIVE policy AS (
    SELECT debounce_seconds*interval '1 second' AS quiet,
           coalesce(reconcile_seconds,$1)*interval '1 second' AS period,local_scans
    FROM scan_automation WHERE enabled AND NOT (SELECT paused FROM operations_queue) LIMIT 1
), capacity AS (
    SELECT greatest(0,least($2,(SELECT scan_queue FROM automatic_scan_limits))-count(*)) AS slots
    FROM scan_jobs WHERE kind='scan' AND state IN ('queued','retry_wait')
), hints AS MATERIALIZED (
    SELECT c.root_id,c.path,c.first_seen,c.deferrals,
           greatest(c.not_before,c.changed_at+p.quiet)<=statement_timestamp() AS stable
    FROM scan_changes c CROSS JOIN policy p
), ancestry(root_id,path,stable,first_seen,deferrals,parent) AS (
    -- Generate only proper ancestors. Comparing every quiet path to all
    -- active paths makes large bursts quadratic even with an empty queue.
    SELECT root_id,path,stable,first_seen,deferrals,left(path,-strpos(reverse(path),'/'))
    FROM hints WHERE strpos(path,'/')>0
    UNION ALL
    SELECT root_id,path,stable,first_seen,deferrals,left(parent,-strpos(reverse(parent),'/'))
    FROM ancestry WHERE strpos(parent,'/')>0
), eligible AS (
    SELECT root_id,path,first_seen,deferrals FROM hints WHERE stable AND path<>''
    EXCEPT
    -- Suppress both a quiet parent of a changing book and a quiet child
    -- inside a changing book, without blocking siblings.
    SELECT a.root_id,CASE WHEN a.stable THEN a.path ELSE a.parent END,
           CASE WHEN a.stable THEN a.first_seen ELSE p.first_seen END,
           CASE WHEN a.stable THEN a.deferrals ELSE p.deferrals END
    FROM ancestry a JOIN hints p ON p.root_id=a.root_id AND p.path=a.parent AND p.stable<>a.stable
), candidates AS (
    SELECT *,row_number() OVER (PARTITION BY root_id ORDER BY first_seen,path) AS n
    FROM eligible
), batches AS (
    SELECT root_id,array_agg(path ORDER BY first_seen,path) AS paths,max(deferrals) AS batch_delay
    FROM candidates WHERE n<=64 GROUP BY root_id
), roots AS (
    SELECT r.library_id,r.root_id,coalesce(r.reconciled_at,r.configured_at) AS checked,
           coalesce(r.reconciled_at,r.configured_at)+p.period<=statement_timestamp() AS due,
           p.local_scans AND r.availability<>'offline' AS local_ok,
           coalesce(bool_and(h.stable),true) AS quiet,
           coalesce(bool_or(h.path=''),false) AS needs_root,
           coalesce(bool_or(h.path='' AND NOT h.stable),false) AS root_busy,
           min(h.first_seen) AS first_seen,coalesce(max(h.deferrals) FILTER (WHERE h.path=''),0) AS deferrals,
           -- Different books may take turns being busy. As each quiet book
           -- leaves the inbox, min(first_seen) advances even if the library
           -- has never been quiet. Anchor the deadline to the last root
           -- check too, allowing at most one extra quiet window or period.
           (min(h.first_seen)+p.period<=statement_timestamp() OR
            coalesce(r.reconciled_at,r.configured_at)+p.period+least(p.period,p.quiet)<=statement_timestamp()
           ) AS prolonged
    FROM library_roots r CROSS JOIN policy p LEFT JOIN hints h USING(root_id)
    WHERE r.detached_at IS NULL AND NOT EXISTS (
        SELECT FROM scan_jobs j WHERE j.kind='scan' AND j.library_id=r.library_id
          AND j.state IN ('queued','retry_wait','running','cancel_requested'))
    GROUP BY r.root_id,p.local_scans,p.period,p.quiet
), plans AS (
    SELECT r.*,b.batch_delay,CASE
        WHEN (quiet AND (due OR needs_root OR NOT local_ok)) OR (due AND prolonged)
            THEN NULL::text[]
        WHEN local_ok AND NOT root_busy THEN coalesce(b.paths,ARRAY[]::text[])
        ELSE ARRAY[]::text[] END AS paths
    FROM roots r LEFT JOIN batches b USING(root_id)
    WHERE due OR first_seen IS NOT NULL
), ready AS (
    SELECT DISTINCT ON (library_id) * FROM plans
    WHERE paths IS NULL OR cardinality(paths)>0
    ORDER BY library_id,coalesce(first_seen,checked),root_id
), added AS (
    INSERT INTO scan_jobs(library_id,mode,priority,automatic,target_root_id,local_paths,deferrals)
    SELECT library_id,'incremental',10,true,root_id,paths,
           CASE WHEN paths IS NULL THEN deferrals ELSE batch_delay END FROM ready
    ORDER BY coalesce(first_seen,checked),root_id LIMIT (SELECT slots FROM capacity)
    RETURNING target_root_id,local_paths
)
-- A concurrent event arriving during scheduling must survive this DELETE.
DELETE FROM scan_changes c USING added a,policy p
WHERE c.root_id=a.target_root_id AND c.changed_at<=statement_timestamp()
  AND (a.local_paths IS NULL OR c.path=ANY(a.local_paths))
  AND greatest(c.not_before,c.changed_at+p.quiet)<=statement_timestamp()
