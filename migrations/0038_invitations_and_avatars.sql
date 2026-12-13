-- A batch is both the operator's unit of work and the durable resume point.
-- Only digests are stored for the codes. Never extend the life of a legacy code.
CREATE TABLE invite_batches (
    batch_id uuid PRIMARY KEY,
    created_by uuid NOT NULL REFERENCES users,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    note text NOT NULL DEFAULT '' CHECK (length(note) <= 64),
    quantity bigint NOT NULL CHECK (quantity > 0),
    generated bigint NOT NULL DEFAULT 0 CHECK (generated BETWEEN 0 AND quantity),
    library_id uuid REFERENCES libraries,
    group_id uuid REFERENCES access_groups,
    group_revision bigint,
    membership_days integer CHECK (membership_days BETWEEN 1 AND 3650),
    cancelled_at timestamptz,
    CHECK (library_id IS NULL OR group_id IS NULL)
);
CREATE INDEX invite_batches_recent ON invite_batches (created_at DESC, batch_id);
CREATE INDEX invite_batches_pending_group ON invite_batches (group_id)
    WHERE group_id IS NOT NULL AND cancelled_at IS NULL AND generated < quantity;

INSERT INTO invite_batches(batch_id,created_by,created_at,quantity,generated,library_id,group_id,membership_days)
SELECT invite_id,created_by,created_at,1,1,library_id,group_id,membership_days FROM invitations;
ALTER TABLE invitations RENAME COLUMN expires_at TO legacy_until;
ALTER TABLE invitations ALTER COLUMN legacy_until DROP NOT NULL,
    ADD COLUMN batch_id uuid REFERENCES invite_batches,
    ADD COLUMN position bigint NOT NULL DEFAULT 1 CHECK (position>0);
UPDATE invitations SET batch_id=invite_id;
ALTER TABLE invitations ALTER COLUMN batch_id SET NOT NULL,
    ADD UNIQUE (batch_id, position);

-- All new codes work until consumed or revoked. Older, time-limited codes
-- retain their original restriction, including those already invalid on upgrade.
CREATE VIEW invite_state WITH (security_invoker = true) AS
SELECT i.*,CASE
    WHEN uses>=max_uses THEN 'used'
    WHEN revoked_at IS NOT NULL OR legacy_until<=statement_timestamp() THEN 'revoked'
    ELSE 'active' END AS status
FROM invitations i;

CREATE INDEX account_events_by_invite ON account_events ((details->>'invite_id'),event_id DESC)
    WHERE action='account_joined' AND details->>'invite_id' IS NOT NULL;
ALTER TABLE auth_budgets DROP CONSTRAINT auth_budgets_lane_check,
    ADD CHECK (lane IN ('login','join','recover','enroll','invite'));

CREATE TABLE account_avatars (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    avatar_id uuid NOT NULL DEFAULT gen_random_uuid(),
    jpeg bytea NOT NULL CHECK (octet_length(jpeg) BETWEEN 1 AND 131072)
);

CREATE FUNCTION forget_avatar() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM account_avatars WHERE user_id=NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION forget_avatar() FROM PUBLIC;
CREATE TRIGGER erase_avatar AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION forget_avatar();

-- ICU secondary strength preserves accents and ignores case. Never merge
-- identities that already existed with the same spelling in different cases.
ALTER TABLE users ADD COLUMN legacy_name_collision boolean NOT NULL DEFAULT false;
WITH collisions AS (
    SELECT username COLLATE library_name_order AS name
    FROM users GROUP BY 1 HAVING count(*)>1
)
UPDATE users u SET legacy_name_collision=true FROM collisions c
WHERE u.username COLLATE library_name_order=c.name;

CREATE UNIQUE INDEX users_login_name ON users (username COLLATE library_name_order)
    WHERE NOT legacy_name_collision;
CREATE INDEX users_legacy_login_name ON users (username COLLATE library_name_order)
    WHERE legacy_name_collision;

-- Old collisions can only shrink. Keep their spellings reserved for as long
-- as a member of the collision still exists, including for direct inserts.
CREATE FUNCTION reserve_legacy_login_name() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF EXISTS (SELECT FROM users WHERE legacy_name_collision
               AND username COLLATE library_name_order = NEW.username) THEN
        RETURN NULL;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER reserve_legacy_login_name BEFORE INSERT ON users
FOR EACH ROW EXECUTE FUNCTION reserve_legacy_login_name();
