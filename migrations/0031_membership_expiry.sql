ALTER TABLE invitations ADD COLUMN membership_days integer CHECK (membership_days BETWEEN 1 AND 3650);
ALTER TABLE users ADD COLUMN membership_expires_at timestamptz,
    ADD COLUMN points_balance bigint NOT NULL DEFAULT 0 CHECK (points_balance BETWEEN 0 AND 9007199254740991);
ALTER TABLE site_rules ADD COLUMN points_enabled boolean NOT NULL DEFAULT false,
    ADD COLUMN points_per_day integer NOT NULL DEFAULT 1 CHECK (points_per_day>0);

CREATE INDEX users_membership_expiry ON users(membership_expires_at, user_id)
    WHERE membership_expires_at IS NOT NULL AND NOT is_operator AND erased_at IS NULL;

CREATE TABLE membership_point_events (
    user_id uuid NOT NULL REFERENCES users,
    kind text NOT NULL,
    idempotency_key uuid NOT NULL,
    actor uuid NOT NULL REFERENCES users,
    delta bigint NOT NULL CHECK (delta BETWEEN -9007199254740991 AND 9007199254740991),
    balance_after bigint NOT NULL CHECK (balance_after BETWEEN 0 AND 9007199254740991),
    reason text CHECK (char_length(reason) BETWEEN 1 AND 200 AND btrim(reason)<>''),
    days integer CHECK (days BETWEEN 1 AND 3650),
    max_points bigint CHECK (max_points BETWEEN 1 AND 9007199254740991),
    membership_expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    PRIMARY KEY (user_id,kind,idempotency_key),
    CHECK (CASE kind
        WHEN 'adjust' THEN delta<>0 AND reason IS NOT NULL AND days IS NULL
            AND max_points IS NULL AND membership_expires_at IS NULL
        WHEN 'renew' THEN delta<0 AND reason IS NULL AND days IS NOT NULL
            AND max_points IS NOT NULL AND -delta<=max_points AND membership_expires_at IS NOT NULL
        WHEN 'extend' THEN delta=0 AND reason IS NULL AND days IS NOT NULL
            AND max_points IS NULL AND membership_expires_at IS NOT NULL
        ELSE false
    END)
);
CREATE INDEX membership_point_events_recent ON membership_point_events(user_id,created_at DESC,idempotency_key DESC);

-- Both closure paths hold the account row lock. Keep the existing tombstone
-- and erasure triggers so audit and shared catalogue identities remain valid.
CREATE FUNCTION erase_reader_account(subject uuid) RETURNS void
LANGUAGE plpgsql SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    UPDATE users SET disabled_at=COALESCE(disabled_at,clock_timestamp()),
        erased_at=clock_timestamp(),username='erased:'||gen_random_uuid(),
        password_hash='$argon2id$erased',preferences=DEFAULT,totp_key=NULL,totp_step=DEFAULT,
        membership_expires_at=NULL,points_balance=DEFAULT
        WHERE user_id=subject;
    DELETE FROM account_tokens WHERE user_id=subject;
    DELETE FROM membership_point_events WHERE user_id=subject;
    DELETE FROM account_exports WHERE user_id=subject;
    DELETE FROM feedback WHERE user_id=subject;
    DELETE FROM catalog_receipts WHERE user_id=subject;
    DELETE FROM user_shelf WHERE user_id=subject;
    DELETE FROM user_bookmarks WHERE user_id=subject;
    DELETE FROM user_completion WHERE user_id=subject;
    DELETE FROM user_progress WHERE user_id=subject;
    DELETE FROM playback_events WHERE user_id=subject;
    DELETE FROM playback_conflicts WHERE user_id=subject;
    DELETE FROM playback_batches WHERE user_id=subject;
    DELETE FROM playback_branch_progress p USING playback_sessions s
        WHERE p.session_id=s.session_id AND s.user_id=subject;
    DELETE FROM playback_sessions WHERE user_id=subject;
    DELETE FROM download_transfers WHERE user_id=subject;
    DELETE FROM download_leases WHERE user_id=subject;
    DELETE FROM credential_families f USING devices d WHERE f.device_id=d.device_id AND d.user_id=subject;
    DELETE FROM devices WHERE user_id=subject;
    DELETE FROM library_grants WHERE user_id=subject;
END $$;
REVOKE ALL ON FUNCTION erase_reader_account(uuid) FROM PUBLIC;

CREATE OR REPLACE FUNCTION decide_account_closure(subject uuid, erase boolean) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    UPDATE users SET closure_decided_at=clock_timestamp()
      WHERE user_id=subject AND NOT is_operator AND erased_at IS NULL
        AND closure_requested_at IS NOT NULL AND closure_decided_at IS NULL;
    IF NOT FOUND THEN RETURN false; END IF;
    IF erase THEN PERFORM erase_reader_account(subject); END IF;
    RETURN true;
END $$;

CREATE FUNCTION expire_membership_account() RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    subject uuid;
BEGIN
    SELECT user_id INTO subject FROM users
      WHERE NOT is_operator AND erased_at IS NULL
        AND membership_expires_at <= statement_timestamp() - interval '168 hours'
      ORDER BY membership_expires_at,user_id LIMIT 1 FOR NO KEY UPDATE SKIP LOCKED;
    IF NOT FOUND THEN RETURN false; END IF;

    -- Read again under the same row lock used by renewal. An account whose
    -- extension committed before we acquired the lock is no longer eligible.
    UPDATE users SET closure_decided_at=clock_timestamp()
      WHERE user_id=subject AND NOT is_operator AND erased_at IS NULL
        AND membership_expires_at + interval '168 hours' <= clock_timestamp();
    IF NOT FOUND THEN RETURN false; END IF;
    PERFORM erase_reader_account(subject);
    INSERT INTO account_events(subject,action) VALUES(subject,'membership_account_erased');
    RETURN true;
END $$;
REVOKE ALL ON FUNCTION expire_membership_account() FROM PUBLIC;

CREATE OR REPLACE FUNCTION lock_catalog_batch_actor(actor_id uuid,library uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    PERFORM 1 FROM users WHERE user_id=actor_id AND disabled_at IS NULL AND erased_at IS NULL
        FOR NO KEY UPDATE;
    IF NOT FOUND THEN RETURN false; END IF;
    RETURN EXISTS (SELECT FROM users u JOIN library_grants g USING(user_id)
                  WHERE u.user_id=actor_id
                    AND (u.is_operator OR u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())
                    AND g.library_id=library AND COALESCE(g.can_edit,g.can_manage));
END $$;
