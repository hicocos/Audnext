CREATE TABLE reader_email (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    email text CHECK (octet_length(email) BETWEEN 1 AND 254),
    binding_id uuid,
    enabled boolean NOT NULL DEFAULT false,
    pending_email text CHECK (octet_length(pending_email) BETWEEN 1 AND 254),
    challenge_id uuid,
    challenge_hash bytea CHECK (octet_length(challenge_hash)=32),
    challenge_expires_at timestamptz,
    guesses integer NOT NULL DEFAULT 0 CHECK (guesses BETWEEN 0 AND 5),
    resend_after timestamptz NOT NULL DEFAULT '-infinity',
    welcome_until timestamptz,
    CHECK ((email IS NULL)=(binding_id IS NULL)),
    CHECK ((pending_email IS NULL)=(challenge_id IS NULL)),
    CHECK ((pending_email IS NULL)=(challenge_hash IS NULL)),
    CHECK ((pending_email IS NULL)=(challenge_expires_at IS NULL))
);

-- Opting out or changing a verified address invalidates its binding. Resolve
-- the actual recipient at dispatch so the queue never stores previous addresses.
CREATE TABLE reader_email_outbox (
    message_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES reader_email ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('verify','welcome','renewed','expiring','expired','grace_ending','feedback')),
    event_key text NOT NULL,
    binding_id uuid NOT NULL,
    membership_expires_at timestamptz,
    days integer CHECK (days BETWEEN 1 AND 3650),
    code text CHECK (code ~ '^[0-9]{6}$'),
    due_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    discard_at timestamptz NOT NULL,
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 6),
    lease_id uuid,
    finished_at timestamptz,
    UNIQUE (user_id,kind,event_key),
    CHECK ((kind='renewed')=(days IS NOT NULL)),
    CHECK ((kind IN ('renewed','expiring','expired','grace_ending'))=(membership_expires_at IS NOT NULL)),
    CHECK ((kind='verify' AND finished_at IS NULL)=(code IS NOT NULL)),
    CHECK (finished_at IS NULL OR lease_id IS NULL)
);
CREATE INDEX reader_email_outbox_due ON reader_email_outbox ((kind='verify') DESC,due_at,message_id)
    WHERE finished_at IS NULL;
CREATE INDEX reader_email_outbox_discard ON reader_email_outbox (discard_at,message_id);

CREATE VIEW reader_email_sendable AS
SELECT o.message_id, o.kind, u.username,
       CASE WHEN o.kind='verify' THEN e.pending_email ELSE e.email END AS recipient,
       o.membership_expires_at,
       o.days,o.code
  FROM reader_email_outbox o JOIN reader_email e USING (user_id) JOIN users u USING (user_id)
 WHERE o.finished_at IS NULL AND o.discard_at>statement_timestamp()
   AND NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
   AND (u.membership_expires_at IS NULL OR u.membership_expires_at+interval '168 hours'>statement_timestamp())
   AND (o.membership_expires_at IS NULL OR o.membership_expires_at=u.membership_expires_at)
   AND CASE WHEN o.kind='verify' THEN o.binding_id=e.challenge_id AND e.guesses<5
         AND e.challenge_expires_at>statement_timestamp()
       ELSE e.enabled AND o.binding_id=e.binding_id END;

CREATE FUNCTION maintain_reader_email_outbox() RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    DELETE FROM reader_email_outbox WHERE message_id IN (
        SELECT message_id FROM reader_email_outbox
         WHERE discard_at<=statement_timestamp()
         ORDER BY discard_at,message_id LIMIT 256 FOR UPDATE SKIP LOCKED
    );
    DELETE FROM reader_email_outbox WHERE message_id IN (
        SELECT o.message_id FROM reader_email_outbox o
         WHERE o.finished_at IS NULL AND NOT EXISTS (
            SELECT FROM reader_email_sendable s WHERE s.message_id=o.message_id
         )
         LIMIT 256 FOR UPDATE SKIP LOCKED
    );
    UPDATE reader_email_outbox
       SET finished_at=statement_timestamp(),lease_id=NULL,code=NULL
     WHERE message_id IN (
        SELECT message_id FROM reader_email_outbox
         WHERE finished_at IS NULL AND attempts=6 AND due_at<=statement_timestamp()
         LIMIT 256 FOR UPDATE SKIP LOCKED
    );
    IF NOT EXISTS (SELECT FROM smtp_settings WHERE singleton AND enabled) THEN RETURN; END IF;

    -- Each window is half-open. A worker coming back during a window can
    -- enqueue the reminder with the current expiry and recipient binding.
    WITH windows(kind,earliest_expiry,latest_expiry,keep_for) AS (
        VALUES
            ('expiring',interval '0',interval '72 hours',interval '0'),
            ('expired',interval '-144 hours',interval '0',interval '144 hours'),
            ('grace_ending',interval '-168 hours',interval '-144 hours',interval '168 hours')
    ), eligible AS (
        SELECT u.user_id,w.kind,e.binding_id,u.membership_expires_at AS expiry,w.keep_for,
               extract(epoch FROM u.membership_expires_at)::text AS event_key
          FROM windows w JOIN users u
            ON u.membership_expires_at>statement_timestamp()+w.earliest_expiry
           AND u.membership_expires_at<=statement_timestamp()+w.latest_expiry
          JOIN reader_email e USING (user_id)
         WHERE NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND e.enabled AND e.binding_id IS NOT NULL
           AND NOT EXISTS (SELECT FROM reader_email_outbox o
                            WHERE o.user_id=u.user_id AND o.kind=w.kind
                              AND o.event_key=extract(epoch FROM u.membership_expires_at)::text)
         ORDER BY u.membership_expires_at,u.user_id,w.kind
         LIMIT 128 FOR NO KEY UPDATE OF u SKIP LOCKED
    )
    INSERT INTO reader_email_outbox(user_id,kind,event_key,binding_id,membership_expires_at,discard_at)
    SELECT user_id,kind,event_key,binding_id,expiry,expiry+keep_for FROM eligible
    ON CONFLICT (user_id,kind,event_key) DO NOTHING;
END $$;
REVOKE ALL ON FUNCTION maintain_reader_email_outbox() FROM PUBLIC;

CREATE FUNCTION clean_reader_email_on_user_update() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    IF OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL THEN
        DELETE FROM reader_email WHERE user_id=NEW.user_id;
    ELSIF OLD.disabled_at IS DISTINCT FROM NEW.disabled_at AND NEW.disabled_at IS NOT NULL THEN
        UPDATE reader_email SET binding_id=gen_random_uuid() WHERE user_id=NEW.user_id AND binding_id IS NOT NULL;
        DELETE FROM reader_email_outbox WHERE user_id=NEW.user_id AND finished_at IS NULL;
    ELSIF OLD.membership_expires_at IS DISTINCT FROM NEW.membership_expires_at THEN
        DELETE FROM reader_email_outbox WHERE user_id=NEW.user_id AND finished_at IS NULL
          AND membership_expires_at IS NOT NULL AND membership_expires_at IS DISTINCT FROM NEW.membership_expires_at;
    END IF;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION clean_reader_email_on_user_update() FROM PUBLIC;
CREATE TRIGGER clean_reader_email_on_user_update
AFTER UPDATE OF erased_at,disabled_at,membership_expires_at ON users
FOR EACH ROW EXECUTE FUNCTION clean_reader_email_on_user_update();
