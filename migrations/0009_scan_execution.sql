-- Upgrade only after the v8 API/worker fleet has stopped and its probe trees drained.
DO $$
BEGIN
    IF EXISTS (SELECT FROM scan_jobs WHERE state IN ('running','cancel_requested'))
       AND current_setting('ab.scan_v8_drained', true) IS DISTINCT FROM 'on' THEN
        RAISE EXCEPTION 'Stop v8 services and verify probe trees have exited before setting ab.scan_v8_drained=on';
    END IF;
END $$;

ALTER TABLE scan_jobs
    DROP CONSTRAINT scan_jobs_state_check,
    ADD CONSTRAINT scan_jobs_state_check CHECK (
        state IN ('queued','running','retry_wait','succeeded','failed','cancel_requested','cancelled')
    ),
    ADD COLUMN kind text NOT NULL DEFAULT 'scan' CHECK (kind='scan'),
    ADD COLUMN parameters_sha256 bytea GENERATED ALWAYS AS
        (sha256(('scan:' || library_id::text || ':' || mode)::bytea)) STORED,
    ADD COLUMN priority smallint NOT NULL DEFAULT 50 CHECK (priority BETWEEN 0 AND 100),
    ADD COLUMN max_attempts smallint NOT NULL DEFAULT 3 CHECK (max_attempts BETWEEN 1 AND 10),
    ADD COLUMN submitted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    ADD COLUMN worker_id uuid,
    ADD COLUMN slot smallint CHECK (slot BETWEEN 1 AND 32),
    ADD COLUMN lease_until timestamptz,
    ADD COLUMN heartbeat_at timestamptz,
    ADD COLUMN result jsonb;
UPDATE scan_jobs SET submitted_at=available_at;

CREATE TABLE scan_attempts (
    job_id uuid NOT NULL REFERENCES scan_jobs,
    generation bigint NOT NULL CHECK (generation > 0),
    worker_id uuid,
    slot smallint CHECK (slot BETWEEN 1 AND 32),
    ready_at timestamptz NOT NULL,
    started_at timestamptz NOT NULL,
    heartbeat_at timestamptz,
    lease_until timestamptz,
    ended_at timestamptz,
    outcome text CHECK (outcome IN ('succeeded','failed','expired','cancelled')),
    error_code text,
    recovery_reason text,
    reaped_at timestamptz,
    reap_evidence text CHECK (reap_evidence IN ('slot_released','v8_operator_drain')),
    counts jsonb,
    PRIMARY KEY (job_id,generation),
    CHECK ((outcome IS NULL) = (ended_at IS NULL)),
    CHECK ((reaped_at IS NULL) = (reap_evidence IS NULL))
);

INSERT INTO scan_attempts(job_id,generation,ready_at,started_at,ended_at,outcome,error_code,
                          recovery_reason,reaped_at,reap_evidence,counts)
SELECT job_id,generation,available_at,coalesce(started_at,available_at),
       coalesce(ended_at,clock_timestamp()),
       CASE state WHEN 'running' THEN 'expired' WHEN 'cancel_requested' THEN 'cancelled'
                  ELSE state END,
       CASE state WHEN 'running' THEN 'V8_EXECUTION_INTERRUPTED' ELSE error_code END,
       CASE WHEN state IN ('running','cancel_requested') THEN 'v8_operator_drain' ELSE 'v8_history' END,
       CASE WHEN state IN ('running','cancel_requested') THEN clock_timestamp() END,
       CASE WHEN state IN ('running','cancel_requested') THEN 'v8_operator_drain' END,
       jsonb_build_object('enumerated',enumerated,'processed',processed,'cache_hits',cache_hits,
                          'probe_calls',probe_calls,'catalog_writes',catalog_writes)
FROM scan_jobs WHERE generation > 0;
UPDATE scan_runs SET state='interrupted' WHERE state='enumerating';
UPDATE scan_jobs SET state='retry_wait',error_code='V8_EXECUTION_INTERRUPTED',
    available_at=clock_timestamp(),ended_at=NULL
WHERE state='running';
UPDATE scan_jobs SET state='cancelled',ended_at=clock_timestamp()
WHERE state='cancel_requested';
UPDATE scan_jobs SET result=jsonb_build_object('coverage',coverage,'processed',processed)
WHERE state='succeeded';
DELETE FROM scan_workers;
ALTER TABLE scan_jobs ADD CONSTRAINT scan_jobs_execution CHECK (
    (state IN ('running','cancel_requested') AND worker_id IS NOT NULL AND slot IS NOT NULL
        AND lease_until IS NOT NULL AND heartbeat_at IS NOT NULL)
    OR
    (state NOT IN ('running','cancel_requested') AND worker_id IS NULL AND slot IS NULL
        AND lease_until IS NULL AND heartbeat_at IS NULL)
);

ALTER TABLE scan_runs ADD COLUMN execution_generation bigint;
UPDATE scan_runs r SET execution_generation=j.generation FROM scan_jobs j WHERE r.job_id=j.job_id;
ALTER TABLE scan_runs
    ALTER COLUMN execution_generation SET NOT NULL,
    DROP CONSTRAINT scan_runs_pkey,
    ADD PRIMARY KEY (job_id,execution_generation,root_id),
    ADD FOREIGN KEY (job_id,execution_generation) REFERENCES scan_attempts;

DROP INDEX scan_jobs_page;
DROP INDEX scan_jobs_library_page;
DROP INDEX scan_jobs_queue;
CREATE INDEX scan_jobs_page ON scan_jobs (submitted_at DESC,job_id DESC);
CREATE INDEX scan_jobs_library_page ON scan_jobs (library_id,submitted_at DESC,job_id DESC);
CREATE INDEX scan_jobs_queue ON scan_jobs (priority DESC,available_at,job_id)
    WHERE state IN ('queued','retry_wait');
CREATE INDEX scan_jobs_expiry ON scan_jobs (lease_until,job_id) WHERE slot IS NOT NULL;
CREATE UNIQUE INDEX scan_jobs_slot ON scan_jobs (slot) WHERE slot IS NOT NULL;

CREATE TABLE scan_limits (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    active_slots smallint NOT NULL DEFAULT 2 CHECK (active_slots BETWEEN 1 AND 32),
    storage_id uuid,
    delayed_retries integer NOT NULL DEFAULT 64 CHECK (delayed_retries BETWEEN 0 AND 1000)
);
INSERT INTO scan_limits DEFAULT VALUES;
