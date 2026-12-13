-- All existing readers, including the media and playback services, continue to
-- authorize against library_grants and library_downloaders. Only pairs covered
-- by at least one group need an additional copy of the user's direct rights.
CREATE TABLE access_groups (
    group_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 64),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 256),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    retired_at timestamptz
);
CREATE UNIQUE INDEX access_group_names ON access_groups (lower(name)) WHERE retired_at IS NULL;

CREATE TABLE access_group_rights (
    group_id uuid NOT NULL REFERENCES access_groups,
    library_id uuid NOT NULL REFERENCES libraries,
    can_read boolean NOT NULL,
    can_play boolean NOT NULL,
    can_download boolean NOT NULL,
    can_edit boolean NOT NULL,
    can_manage boolean NOT NULL,
    can_publish boolean NOT NULL,
    PRIMARY KEY (group_id, library_id),
    CHECK (can_read OR (NOT can_play AND NOT can_download)),
    CHECK (can_read OR can_edit OR can_manage OR can_publish)
);
CREATE TABLE access_group_members (
    group_id uuid NOT NULL REFERENCES access_groups,
    user_id uuid NOT NULL REFERENCES users,
    PRIMARY KEY (group_id, user_id)
);
CREATE INDEX access_memberships ON access_group_members (user_id, group_id);
CREATE TABLE individual_grants (
    user_id uuid NOT NULL REFERENCES users,
    library_id uuid NOT NULL REFERENCES libraries,
    assigned boolean NOT NULL,
    can_read boolean NOT NULL,
    can_play boolean,
    can_download boolean NOT NULL,
    can_edit boolean,
    can_manage boolean NOT NULL,
    can_publish boolean,
    PRIMARY KEY (user_id, library_id),
    CHECK (NOT can_download OR can_read)
);

-- Run in the membership/grant transaction, after locking the affected users.
-- The old nullable permission defaults are preserved when the last group leaves.
CREATE FUNCTION apply_access_groups(affected uuid[]) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    INSERT INTO individual_grants
        (user_id,library_id,assigned,can_read,can_play,can_download,can_edit,can_manage,can_publish)
    SELECT m.user_id,m.library_id,g.user_id IS NOT NULL,COALESCE(g.can_read,false),
        g.can_play,d.user_id IS NOT NULL,g.can_edit,COALESCE(g.can_manage,false),g.can_publish
    FROM (SELECT DISTINCT user_id,library_id FROM access_group_members JOIN access_group_rights USING(group_id)
          WHERE user_id = ANY(affected)) m
    LEFT JOIN library_grants g USING(user_id,library_id)
    LEFT JOIN library_downloaders d USING(user_id,library_id)
    ON CONFLICT DO NOTHING;

    WITH inherited AS (
        SELECT user_id,library_id,bool_or(can_read) AS r,bool_or(can_play) AS p,
               bool_or(can_edit) AS e,bool_or(can_manage) AS m,bool_or(can_publish) AS pub
        FROM access_group_members JOIN access_group_rights USING(group_id)
        WHERE user_id = ANY(affected) GROUP BY user_id,library_id
    )
    INSERT INTO library_grants(user_id,library_id,can_read,can_play,can_edit,can_manage,can_publish)
    SELECT i.user_id,i.library_id,
        i.can_read OR COALESCE(h.r,false),
        CASE WHEN h.r IS NULL THEN i.can_play ELSE (i.can_read AND COALESCE(i.can_play,true)) OR h.p END,
        CASE WHEN h.r IS NULL THEN i.can_edit ELSE COALESCE(i.can_edit,i.can_manage) OR h.e END,
        i.can_manage OR COALESCE(h.m,false),
        CASE WHEN h.r IS NULL THEN i.can_publish ELSE COALESCE(i.can_publish,i.can_manage) OR h.pub END
    FROM individual_grants i LEFT JOIN inherited h USING(user_id,library_id)
    WHERE i.user_id = ANY(affected) AND (i.assigned OR h.r IS NOT NULL)
    ORDER BY i.user_id,i.library_id
    ON CONFLICT (user_id,library_id) DO UPDATE SET
        can_read=excluded.can_read,can_play=excluded.can_play,can_edit=excluded.can_edit,
        can_manage=excluded.can_manage,can_publish=excluded.can_publish
    WHERE (library_grants.can_read,library_grants.can_play,library_grants.can_edit,
           library_grants.can_manage,library_grants.can_publish) IS DISTINCT FROM
          (excluded.can_read,excluded.can_play,excluded.can_edit,excluded.can_manage,excluded.can_publish);

    DELETE FROM library_downloaders d USING individual_grants i
    WHERE (i.user_id,i.library_id)=(d.user_id,d.library_id) AND i.user_id = ANY(affected)
      AND NOT i.can_download AND NOT EXISTS (
          SELECT FROM access_group_members m JOIN access_group_rights r USING(group_id)
          WHERE m.user_id=i.user_id AND r.library_id=i.library_id AND r.can_download);

    INSERT INTO library_downloaders(user_id,library_id)
    SELECT user_id,library_id FROM individual_grants WHERE user_id = ANY(affected) AND can_download
    UNION
    SELECT user_id,library_id FROM access_group_members JOIN access_group_rights USING(group_id)
    WHERE user_id = ANY(affected) AND can_download
    ON CONFLICT DO NOTHING;

    WITH obsolete AS (
        DELETE FROM individual_grants i WHERE i.user_id = ANY(affected) AND NOT EXISTS (
            SELECT FROM access_group_members m JOIN access_group_rights r USING(group_id)
            WHERE m.user_id=i.user_id AND r.library_id=i.library_id)
        RETURNING user_id,library_id,assigned
    )
    DELETE FROM library_grants g USING obsolete o
    WHERE (g.user_id,g.library_id)=(o.user_id,o.library_id) AND NOT o.assigned;
END $$;
REVOKE ALL ON FUNCTION apply_access_groups(uuid[]) FROM PUBLIC;

CREATE FUNCTION forget_access_groups() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM individual_grants WHERE user_id=NEW.user_id;
    WITH previous AS (
        DELETE FROM access_group_members WHERE user_id=NEW.user_id RETURNING group_id
    )
    UPDATE access_groups SET revision=revision+1,updated_at=clock_timestamp()
    WHERE group_id IN (SELECT group_id FROM previous);
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION forget_access_groups() FROM PUBLIC;
CREATE TRIGGER erase_access_groups AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (OLD.erased_at IS NULL AND NEW.erased_at IS NOT NULL)
EXECUTE FUNCTION forget_access_groups();

ALTER TABLE invitations ADD COLUMN group_id uuid REFERENCES access_groups,
    ADD CHECK (group_id IS NULL OR library_id IS NULL);
CREATE INDEX invitations_by_group ON invitations (group_id) WHERE group_id IS NOT NULL AND revoked_at IS NULL;

-- Keep object identities needed by credentials and playback history after the
-- owner removes a device. A removed device can never become active again.
ALTER TABLE devices ADD COLUMN removed_at timestamptz,
    ADD CHECK (removed_at IS NULL OR revoked_at IS NOT NULL);
CREATE INDEX devices_visible ON devices (user_id,created_at,device_id) WHERE removed_at IS NULL;

-- Removing a row from one history never clears the other party's history.
ALTER TABLE account_events ADD COLUMN hidden_from_subject boolean NOT NULL DEFAULT false,
    ADD COLUMN hidden_from_audit boolean NOT NULL DEFAULT false;
CREATE FUNCTION routine_account_event(kind text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT kind IN ('signed_in','signed_out','device_revoked','devices_removed','email_challenge',
                    'job_submitted','catalog_batch_item_saved','feedback_reviewed')
$$;
CREATE INDEX routine_account_events_expiry ON account_events(occurred_at) WHERE routine_account_event(action);
CREATE INDEX removed_routine_events ON account_events(event_id)
    WHERE routine_account_event(action) AND hidden_from_audit AND (hidden_from_subject OR subject IS NULL);
CREATE INDEX important_account_events ON account_events(event_id DESC) WHERE NOT routine_account_event(action);
CREATE TABLE audit_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    routine_days integer NOT NULL DEFAULT 30 CHECK (routine_days IN (7,14,30,60,90,180)),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0)
);
INSERT INTO audit_policy DEFAULT VALUES;

-- In addition to the existing 180-day maximum. Bound maintenance work and never
-- take the audit rows used to reconstruct invite redemptions out of circulation.
CREATE FUNCTION expire_routine_events() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
    DELETE FROM account_events WHERE event_id IN (
        SELECT event_id FROM account_events WHERE routine_account_event(action)
        AND occurred_at < statement_timestamp()-make_interval(days=>(SELECT routine_days FROM audit_policy))
        ORDER BY occurred_at LIMIT 500 FOR UPDATE SKIP LOCKED);
    -- A separate narrow index avoids walking every unexpired event on each tick.
    DELETE FROM account_events WHERE event_id IN (
        SELECT event_id FROM account_events WHERE routine_account_event(action)
        AND hidden_from_audit AND (hidden_from_subject OR subject IS NULL)
        ORDER BY event_id LIMIT 500 FOR UPDATE SKIP LOCKED)
$$;
REVOKE ALL ON FUNCTION expire_routine_events() FROM PUBLIC;

-- A directory may use a marker on the configured read-only parent. Pin both
-- the marker and the individual directory's device/inode at registration.
ALTER TABLE library_roots ADD COLUMN marker_root text,
    ADD CHECK (marker_root IS NULL OR (left(marker_root,1)='/' AND marker_root<>'/'
        AND starts_with(absolute_path,marker_root||'/'))),
    ADD COLUMN detached_at timestamptz,
    DROP CONSTRAINT library_roots_absolute_path_key;
CREATE UNIQUE INDEX bound_library_roots ON library_roots(absolute_path) WHERE detached_at IS NULL;
ALTER TABLE scan_jobs ADD COLUMN target_root_id uuid,
    ADD COLUMN automatic boolean NOT NULL DEFAULT false CHECK (NOT automatic OR kind='scan'),
    ADD COLUMN quiet boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT quiet OR (automatic AND state='succeeded' AND catalog_writes=0
        AND generation=1 AND error_code IS NULL)),
    ADD FOREIGN KEY (library_id,target_root_id) REFERENCES library_roots(library_id,root_id),
    ADD CHECK (target_root_id IS NULL OR (kind='scan' AND target_item_id IS NULL));
-- Reconciliations can run many times a day. Keep the primary list fast
-- without losing successful no-op runs or their evidence in the full history.
CREATE INDEX scan_jobs_changes_page ON scan_jobs (submitted_at DESC,job_id DESC) WHERE NOT quiet;
CREATE OR REPLACE FUNCTION digest_job_parameters() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    NEW.parameters_sha256 := sha256(convert_to(CASE NEW.kind
        WHEN 'scan' THEN 'scan:' || NEW.library_id::text || ':' || NEW.mode
            || COALESCE(':root:' || NEW.target_root_id::text,'')
        WHEN 'cleanup' THEN 'cleanup:' || NEW.mode
        ELSE 'derived:' || NEW.generation_spec::text
    END, 'UTF8'));
    RETURN NEW;
END $$;
DROP TRIGGER scan_jobs_parameters_digest ON scan_jobs;
CREATE TRIGGER scan_jobs_parameters_digest
BEFORE INSERT OR UPDATE OF kind,library_id,mode,generation_spec,target_root_id ON scan_jobs
FOR EACH ROW EXECUTE FUNCTION digest_job_parameters();

-- Serialize with CLI registration, worker scheduling and job submission. Keep
-- write access to root identities out of both service roles.
CREATE FUNCTION bind_scan_directory(actor uuid, existing uuid, new_name text, folder text,
    dev text, ino text, stamp uuid, parent text) RETURNS uuid
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE lib uuid; bound uuid;
BEGIN
    IF (existing IS NULL) = (new_name IS NULL) OR folder='/' OR
        NOT EXISTS (SELECT FROM users WHERE user_id=actor AND is_operator AND disabled_at IS NULL AND erased_at IS NULL)
        OR (existing IS NOT NULL AND NOT EXISTS (
            SELECT FROM library_grants WHERE user_id=actor AND library_id=existing AND can_manage))
    THEN RETURN NULL; END IF;
    PERFORM pg_advisory_xact_lock(6064872021);
    LOCK TABLE library_roots IN SHARE ROW EXCLUSIVE MODE;
    IF EXISTS (SELECT FROM library_roots WHERE detached_at IS NULL AND (
        absolute_path=folder OR starts_with(absolute_path,folder||'/') OR starts_with(folder,absolute_path||'/')
        OR (device=dev AND inode=ino)
        OR (marker=stamp AND (parent IS NULL OR marker_root IS DISTINCT FROM parent))))
        OR (SELECT count(*) FROM library_roots WHERE detached_at IS NULL) >= 1024
        OR EXISTS (SELECT FROM scan_jobs WHERE kind='scan' AND library_id=existing
                   AND state IN ('queued','retry_wait','running','cancel_requested'))
    THEN RETURN NULL; END IF;
    IF existing IS NULL THEN
        IF EXISTS (SELECT FROM libraries WHERE lower(name)=lower(new_name)) THEN RETURN NULL; END IF;
        INSERT INTO libraries(name) VALUES(new_name) RETURNING library_id INTO lib;
        INSERT INTO library_grants(user_id,library_id,can_read,can_play,can_manage)
            VALUES(actor,lib,true,true,true);
    ELSE
        lib := existing;
        UPDATE libraries SET availability=CASE
            WHEN EXISTS (SELECT FROM library_roots WHERE library_id=lib AND detached_at IS NULL
                         AND availability<>'unknown') THEN 'degraded' ELSE 'unknown' END
            WHERE library_id=lib;
    END IF;
    INSERT INTO library_roots(library_id,absolute_path,device,inode,marker,marker_root)
        VALUES(lib,folder,dev,ino,stamp,parent) RETURNING root_id INTO bound;
    RETURN bound;
END $$;
REVOKE ALL ON FUNCTION bind_scan_directory(uuid,uuid,text,text,text,text,uuid,text) FROM PUBLIC;

CREATE FUNCTION detach_scan_directory(actor uuid, lib uuid, bound uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(6064872021);
    LOCK TABLE library_roots IN SHARE ROW EXCLUSIVE MODE;
    IF NOT EXISTS (SELECT FROM users u JOIN library_grants g USING(user_id)
                   WHERE u.user_id=actor AND u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
                   AND g.library_id=lib AND g.can_manage)
        OR EXISTS (SELECT FROM scan_jobs WHERE kind='scan' AND library_id=lib
                   AND state IN ('queued','retry_wait','running','cancel_requested'))
        OR EXISTS (SELECT FROM scan_locations WHERE root_id=bound)
    THEN RETURN false; END IF;
    UPDATE library_roots SET detached_at=clock_timestamp()
        WHERE root_id=bound AND library_id=lib AND detached_at IS NULL;
    IF NOT FOUND THEN RETURN false; END IF;
    UPDATE libraries SET availability=(SELECT CASE
        WHEN bool_and(availability='online') THEN 'online'
        WHEN bool_and(availability='offline') THEN 'offline'
        WHEN count(*)=0 OR bool_and(availability='unknown') THEN 'unknown'
        ELSE 'degraded' END FROM library_roots WHERE library_id=lib AND detached_at IS NULL)
        WHERE library_id=lib;
    RETURN true;
END $$;
REVOKE ALL ON FUNCTION detach_scan_directory(uuid,uuid,uuid) FROM PUBLIC;
