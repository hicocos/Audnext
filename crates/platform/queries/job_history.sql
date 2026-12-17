-- Follow explicit retries back to their original jobs, even across pages,
-- filters and per-user history removals. Manual retries are never quiet.
WITH RECURSIVE retry_chain (original_id, job_id, state, submitted_at) AS (
    SELECT retry_of_job_id, job_id, state, submitted_at
    FROM scan_jobs
    WHERE NOT quiet AND retry_of_job_id IS NOT NULL AND state NOT IN ('failed', 'cancelled')
    UNION
    SELECT parent.retry_of_job_id, r.job_id, r.state, r.submitted_at
    FROM retry_chain r JOIN scan_jobs parent ON parent.job_id = r.original_id
    WHERE parent.retry_of_job_id IS NOT NULL
), job_history AS NOT MATERIALIZED (
    SELECT j.*, r.job_id AS retry_job_id, r.state AS retry_state
    FROM scan_jobs j
    LEFT JOIN (
        -- Any successful retry resolves the failure. Otherwise keep tracking
        -- the newest active retry so a failed-only list can keep refreshing.
        SELECT DISTINCT ON (original_id) original_id, job_id, state
        FROM retry_chain
        ORDER BY original_id, (state = 'succeeded') DESC, submitted_at DESC, job_id DESC
    ) r ON j.state = 'failed' AND r.original_id = j.job_id
), current_jobs AS (
    SELECT * FROM job_history WHERE retry_state IS DISTINCT FROM 'succeeded' AND reconciled_by IS NULL
)
