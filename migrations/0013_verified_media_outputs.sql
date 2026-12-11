-- Keep existing job identities and receipts. Hash parameter text as UTF-8
-- rather than passing it through the bytea escape parser.
ALTER TABLE scan_jobs ALTER COLUMN parameters_sha256 DROP EXPRESSION;
ALTER TABLE scan_jobs ALTER COLUMN parameters_sha256 SET NOT NULL;

CREATE FUNCTION digest_job_parameters() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    NEW.parameters_sha256 := sha256(convert_to(CASE NEW.kind
        WHEN 'scan' THEN 'scan:' || NEW.library_id::text || ':' || NEW.mode
        WHEN 'cleanup' THEN 'cleanup:' || NEW.mode
        ELSE 'derived:' || NEW.generation_spec::text
    END, 'UTF8'));
    RETURN NEW;
END $$;

CREATE TRIGGER scan_jobs_parameters_digest
BEFORE INSERT OR UPDATE OF kind,library_id,mode,generation_spec ON scan_jobs
FOR EACH ROW EXECUTE FUNCTION digest_job_parameters();

-- Some v12 descriptions with backslashes were accepted but hashed after
-- escape decoding. Recalculate their digests from the original JSON.
UPDATE scan_jobs SET generation_spec=generation_spec WHERE generation_spec IS NOT NULL;

-- v12 did not decode HLS segments before publication. Withdraw those old
-- representations. Normal retention handles the already-installed files.
WITH retired AS (
    UPDATE derived_outputs o SET retired_at=clock_timestamp()
    FROM scan_jobs j WHERE j.job_id=o.job_id AND j.mode='hls'
        AND o.snapshot_id IS NOT NULL AND o.retired_at IS NULL
    RETURNING o.job_id
)
UPDATE scan_jobs j SET state='cancel_requested'
FROM retired WHERE j.job_id=retired.job_id AND j.state='running';
