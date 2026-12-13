-- Remove spent/revoked codes, never a usable credential or an unfinished batch.
-- A drained batch retains its idempotency key and pagination anchor. Retrying
-- the original request must not issue another batch after history is cleared.
CREATE FUNCTION remove_invitation_records(whole_batch uuid, codes uuid[]) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    affected uuid[];
    n bigint;
BEGIN
    IF (whole_batch IS NULL) = (codes IS NULL)
        OR cardinality(codes) NOT BETWEEN 1 AND 10000 THEN
        RAISE EXCEPTION 'invalid invitation selection' USING ERRCODE='22023';
    END IF;
    IF whole_batch IS NOT NULL THEN
        affected := ARRAY[whole_batch];
    ELSE
        SELECT array_agg(DISTINCT batch_id) INTO affected FROM invitations
        WHERE invite_id = ANY(codes);
    END IF;
    -- Serialize partial deletes so even two simultaneous last-code removals
    -- leave a cancelled receipt. Use the same batch-before-code order as revoke.
    PERFORM 1 FROM invite_batches WHERE batch_id=ANY(affected)
        ORDER BY batch_id FOR NO KEY UPDATE;
    IF EXISTS (SELECT FROM invite_batches WHERE batch_id=ANY(affected)
                  AND cancelled_at IS NULL AND generated<quantity)
        OR EXISTS (SELECT FROM invite_state WHERE status='active'
                  AND (batch_id=whole_batch OR invite_id=ANY(codes))) THEN
        RETURN -1;
    END IF;
    DELETE FROM invitations i
        WHERE (i.batch_id=whole_batch OR i.invite_id=ANY(codes))
          AND (i.uses>=i.max_uses OR i.revoked_at IS NOT NULL OR i.legacy_until<=statement_timestamp());
    GET DIAGNOSTICS n = ROW_COUNT;
    IF n>0 THEN
        UPDATE invite_batches b SET cancelled_at=coalesce(cancelled_at,statement_timestamp()),
            note='',membership_days=NULL,group_id=NULL,group_revision=NULL,library_id=NULL
        WHERE b.batch_id=ANY(affected)
          AND NOT EXISTS (SELECT FROM invitations i WHERE i.batch_id=b.batch_id);
    END IF;
    RETURN n;
END $$;
REVOKE ALL ON FUNCTION remove_invitation_records(uuid,uuid[]) FROM PUBLIC;

-- Job IDs remain valid for retries, artifact ownership and idempotent writes.
-- Hiding a finished job affects only the operator who removed the history.
CREATE TABLE hidden_job_records (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    job_id uuid NOT NULL REFERENCES scan_jobs ON DELETE CASCADE,
    PRIMARY KEY (user_id,job_id)
);
CREATE INDEX hidden_job_records_by_job ON hidden_job_records(job_id);
CREATE FUNCTION forget_job_records() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    DELETE FROM hidden_job_records WHERE user_id=NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION forget_job_records() FROM PUBLIC;
CREATE TRIGGER erase_job_records AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION forget_job_records();

-- Keep delivery and feedback records independent of each inbox. A later
-- revision reappears automatically, even if a closed case is reopened.
ALTER TABLE feedback_notifications ADD COLUMN dismissed boolean NOT NULL DEFAULT false;
ALTER TABLE feedback ADD COLUMN reader_hidden_revision bigint,
                     ADD COLUMN admin_hidden_revision bigint;

-- Progress, completion, sync receipts and analytics survive a reader clearing
-- their history. A new revision becomes visible again on the next listen.
ALTER TABLE user_progress ADD COLUMN hidden_revision bigint;
ALTER TABLE user_completion ADD COLUMN hidden_revision bigint;
ALTER TABLE playback_events ADD COLUMN hidden_from_history boolean NOT NULL DEFAULT false;
