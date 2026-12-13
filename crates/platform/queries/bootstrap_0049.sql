-- PostgreSQL 17 snapshot at migration 0049. Used only on empty databases.
-- The migration history remains authoritative. See docs/backend.md for regeneration.
-- pg_dump puts functions before the tables referenced by their bodies.
SET LOCAL check_function_bodies = off;

CREATE COLLATION public.discovery_characters (provider = icu, locale = 'und');

CREATE COLLATION public.library_name_order (provider = icu, deterministic = false, locale = 'und-u-ks-level2');

CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;

CREATE TYPE public.credential_transport AS ENUM (
    'web',
    'bearer'
);

CREATE FUNCTION public.account_derived_storage() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    IF TG_TABLE_NAME='derived_files' THEN
        IF TG_OP='INSERT' THEN
            UPDATE derived_usage SET published_bytes=published_bytes+NEW.size_bytes,
                published_files=published_files+1;
        ELSE
            UPDATE derived_usage SET published_bytes=published_bytes-OLD.size_bytes,
                published_files=published_files-1;
        END IF;
    ELSE
        IF TG_OP='INSERT' THEN
            UPDATE derived_usage SET staged_bytes=staged_bytes+NEW.reserved_bytes,
                staged_files=staged_files+NEW.reserved_files;
        ELSE
            UPDATE derived_usage SET staged_bytes=staged_bytes-OLD.reserved_bytes,
                staged_files=staged_files-OLD.reserved_files;
        END IF;
    END IF;
    RETURN NULL;
END $$;

CREATE FUNCTION public.account_limits(account_id uuid) RETURNS TABLE(device_limit integer, playback_limit integer, download_limit integer, download_seconds integer, scan_queue integer, transcode_queue integer, sync_batch integer, admin_batch integer)
    LANGUAGE sql STABLE
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    WITH assigned AS (
        SELECT m.group_id FROM access_group_members m JOIN access_groups g USING(group_id)
        WHERE m.user_id=account_id AND g.retired_at IS NULL
    ), roles AS (
        SELECT group_id FROM assigned
        UNION ALL
        SELECT group_id FROM access_groups WHERE is_default AND NOT EXISTS (SELECT FROM assigned)
    )
    SELECT max(l.device_limit),max(l.playback_limit),max(l.download_limit),max(l.download_seconds),
           max(l.scan_queue),max(l.transcode_queue),max(l.sync_batch),max(l.admin_batch)
    FROM access_group_limits l JOIN roles USING(group_id)
$$;

CREATE FUNCTION public.apply_access_groups(affected uuid[]) RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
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

CREATE FUNCTION public.bind_scan_directory(actor uuid, existing uuid, new_name text, folder text, dev text, ino text, stamp uuid, parent text) RETURNS uuid
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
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

CREATE FUNCTION public.clean_reader_email_on_user_update() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $$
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

CREATE FUNCTION public.close_revoked_playback_device() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    UPDATE playback_sessions
        SET closed=true, target_id=NULL, target_position=NULL, target_job_id=NULL
        WHERE device_id=NEW.device_id AND NOT closed;
    RETURN NEW;
END $$;

CREATE FUNCTION public.close_revoked_playback_library() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    UPDATE playback_sessions s
        SET closed=true, target_id=NULL, target_position=NULL, target_job_id=NULL
        FROM catalog_items i WHERE s.item_id=i.item_id AND NOT s.closed
          AND s.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    RETURN OLD;
END $$;

CREATE FUNCTION public.decide_account_closure(subject uuid, erase boolean) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $$
BEGIN
    UPDATE users SET closure_decided_at=clock_timestamp()
      WHERE user_id=subject AND NOT is_operator AND erased_at IS NULL
        AND closure_requested_at IS NOT NULL AND closure_decided_at IS NULL;
    IF NOT FOUND THEN RETURN false; END IF;
    IF erase THEN PERFORM erase_reader_account(subject); END IF;
    RETURN true;
END $$;

CREATE FUNCTION public.detach_scan_directory(actor uuid, lib uuid, bound uuid) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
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

CREATE FUNCTION public.digest_job_parameters() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    NEW.parameters_sha256 := sha256(convert_to(CASE NEW.kind
        WHEN 'scan' THEN 'scan:' || NEW.library_id::text || ':' || NEW.mode
            || COALESCE(':root:' || NEW.target_root_id::text,'')
        WHEN 'cleanup' THEN 'cleanup:' || NEW.mode
        ELSE 'derived:' || NEW.generation_spec::text
    END, 'UTF8'));
    RETURN NEW;
END $$;

CREATE FUNCTION public.discovery_document(fields text[]) RETURNS text
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    SELECT string_agg(discovery_text(field), E'\n' ORDER BY ord)
    FROM unnest(fields) WITH ORDINALITY AS f(field, ord)
$$;

CREATE FUNCTION public.discovery_short_terms(document text) RETURNS text[]
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    SELECT ARRAY(
        SELECT DISTINCT substr(word, at, size) COLLATE "C"
        FROM regexp_split_to_table(document, '[[:space:]]+') AS word
        CROSS JOIN LATERAL generate_series(1, char_length(word)) AS at
        CROSS JOIN generate_series(1, 2) AS size
        WHERE at + size - 1 <= char_length(word)
        ORDER BY 1
    )
$$;

CREATE FUNCTION public.discovery_text(input text) RETURNS text
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    SELECT btrim(regexp_replace(normalize(input, NFKC) COLLATE discovery_characters, '[^[:alnum:]]+', ' ', 'g'))
$$;

CREATE FUNCTION public.discovery_title(input text) RETURNS text
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    SELECT coalesce(string_agg(
        CASE WHEN part[1] IS NULL THEN part[2]
             ELSE '0' || lpad(length(number)::text, 3, '0') || number END, '' ORDER BY ord), '')
    FROM regexp_matches(left(discovery_text(input),512), '([0-9]+)|([^0-9]+)', 'g')
        WITH ORDINALITY AS parts(part, ord)
    CROSS JOIN LATERAL (VALUES (coalesce(nullif(ltrim(part[1], '0'), ''), '0'))) AS digits(number)
$$;

CREATE FUNCTION public.erase_abs_import_listening() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    DELETE FROM abs_import_listening r USING abs_import_users u
      WHERE (r.source_instance,r.source_user)=(u.source_instance,u.source_user)
        AND u.target_user=NEW.user_id;
    UPDATE abs_import_users SET target_user=NULL WHERE target_user=NEW.user_id;
    RETURN NULL;
END $$;

CREATE FUNCTION public.erase_operations_data() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    DELETE FROM user_presence WHERE user_id=NEW.user_id;
    DELETE FROM catalog_batch_previews WHERE actor=NEW.user_id;
    RETURN NULL;
END $$;

CREATE FUNCTION public.erase_reader_account(subject uuid) RETURNS void
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $_$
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
END $_$;

CREATE FUNCTION public.erase_user_collections() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    DELETE FROM user_collections WHERE user_id = NEW.user_id;
    RETURN NULL;
END $$;

CREATE FUNCTION public.expire_account_resources() RETURNS void
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    DELETE FROM account_exports WHERE export_id IN
        (SELECT export_id FROM account_exports WHERE expires_at<statement_timestamp() LIMIT 50 FOR UPDATE SKIP LOCKED);
    DELETE FROM download_leases WHERE (user_id,device_id,version_id) IN
        (SELECT user_id,device_id,version_id FROM download_leases
         WHERE expires_at<statement_timestamp()
           AND NOT EXISTS (SELECT FROM download_transfers t
                           WHERE (t.user_id,t.device_id,t.version_id)=(download_leases.user_id,download_leases.device_id,download_leases.version_id))
         LIMIT 100 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_events WHERE event_id IN
        (SELECT event_id FROM account_events WHERE occurred_at<statement_timestamp()-interval '180 days' LIMIT 200 FOR UPDATE SKIP LOCKED);
    DELETE FROM account_tokens WHERE token_hash IN
        (SELECT token_hash FROM account_tokens WHERE expires_at<statement_timestamp() LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;

CREATE FUNCTION public.expire_catalog_batch_previews() RETURNS void
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    DELETE FROM catalog_batch_previews WHERE preview_id IN (
        SELECT preview_id FROM catalog_batch_previews WHERE created_at<statement_timestamp()-interval '1 hour'
        ORDER BY created_at LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;

CREATE FUNCTION public.expire_membership_account() RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $$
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

CREATE FUNCTION public.expire_operations_resources() RETURNS jsonb
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
DECLARE
    notifications_count integer;
    feedback_count integer;
    sessions_count integer;
    events_count integer;
    batches_count integer;
    archived_count integer;
BEGIN
    DELETE FROM feedback_notifications WHERE notification_id IN (
        SELECT notification_id FROM feedback_notifications
          WHERE created_at<statement_timestamp()-interval '90 days'
          ORDER BY created_at,notification_id LIMIT 100 FOR UPDATE SKIP LOCKED);
    GET DIAGNOSTICS notifications_count=ROW_COUNT;
    DELETE FROM feedback WHERE feedback_id IN (
        SELECT feedback_id FROM feedback
          WHERE updated_at<statement_timestamp()-interval '365 days'
          ORDER BY updated_at,feedback_id LIMIT 50 FOR UPDATE SKIP LOCKED);
    GET DIAGNOSTICS feedback_count=ROW_COUNT;

    -- Retain identities until long after the offline branch deadline. Slice
    -- large histories into bounded units before removing their session graph.
    WITH expired AS MATERIALIZED (
        SELECT session_id FROM playback_sessions s
        WHERE s.sync_deadline_at<statement_timestamp()-interval '365 days'
          AND s.active_until<statement_timestamp()
        ORDER BY s.sync_deadline_at,s.session_id LIMIT 8 FOR UPDATE SKIP LOCKED
    ), selected AS MATERIALIZED (
        SELECT e.user_id,e.event_id FROM expired x CROSS JOIN LATERAL (
            SELECT user_id,event_id FROM playback_events WHERE session_id=x.session_id
            ORDER BY sequence LIMIT 200 FOR UPDATE SKIP LOCKED
        ) e LIMIT 200
    )
    DELETE FROM playback_events e USING selected x WHERE (e.user_id,e.event_id)=(x.user_id,x.event_id);
    GET DIAGNOSTICS events_count=ROW_COUNT;

    WITH expired AS MATERIALIZED (
        SELECT session_id FROM playback_sessions s
        WHERE s.sync_deadline_at<statement_timestamp()-interval '365 days'
          AND s.active_until<statement_timestamp()
        ORDER BY s.sync_deadline_at,s.session_id LIMIT 8 FOR UPDATE SKIP LOCKED
    ), selected AS MATERIALIZED (
        SELECT b.user_id,b.batch_id FROM expired x CROSS JOIN LATERAL (
            SELECT user_id,batch_id FROM playback_batches b WHERE session_id=x.session_id
             AND NOT EXISTS (SELECT FROM playback_events e WHERE e.session_id=x.session_id AND e.batch_id=b.batch_id)
             ORDER BY batch_id LIMIT 100 FOR UPDATE SKIP LOCKED
        ) b LIMIT 100
    ), conflicts AS (
        DELETE FROM playback_conflicts c USING selected x WHERE (c.user_id,c.batch_id)=(x.user_id,x.batch_id)
    ), removed AS (
        DELETE FROM playback_batches b USING selected x
          WHERE (b.user_id,b.batch_id)=(x.user_id,x.batch_id)
          RETURNING b.user_id,b.batch_id,b.session_id
    )
    INSERT INTO archived_playback_receipts(user_id,batch_id,device_id,item_id)
        SELECT b.user_id,b.batch_id,s.device_id,s.item_id FROM removed b JOIN playback_sessions s USING(session_id);
    GET DIAGNOSTICS batches_count=ROW_COUNT;

    DELETE FROM archived_playback_receipts a USING (
        SELECT user_id,batch_id FROM archived_playback_receipts
          WHERE archived_at<statement_timestamp()-interval '365 days'
          ORDER BY archived_at,user_id,batch_id LIMIT 100 FOR UPDATE SKIP LOCKED
    ) expired WHERE (a.user_id,a.batch_id)=(expired.user_id,expired.batch_id);
    GET DIAGNOSTICS archived_count=ROW_COUNT;

    WITH expired AS MATERIALIZED (
        SELECT session_id FROM playback_sessions s
        WHERE s.sync_deadline_at<statement_timestamp()-interval '365 days'
          AND s.active_until<statement_timestamp()
          AND NOT EXISTS (SELECT FROM playback_batches b WHERE b.session_id=s.session_id)
        ORDER BY s.sync_deadline_at,s.session_id LIMIT 8 FOR UPDATE SKIP LOCKED
    ), branches AS (
        DELETE FROM playback_branch_progress p USING expired x WHERE p.session_id=x.session_id
    )
    DELETE FROM playback_sessions s USING expired x WHERE s.session_id=x.session_id;
    GET DIAGNOSTICS sessions_count=ROW_COUNT;
    RETURN jsonb_build_object('notifications',notifications_count,'feedback',feedback_count,'sessions',sessions_count,
        'events',events_count,'batches',batches_count,'archived_receipts',archived_count);
END $$;

CREATE FUNCTION public.expire_routine_events() RETURNS void
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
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

CREATE FUNCTION public.expire_user_presence() RETURNS void
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
    DELETE FROM user_presence WHERE (user_id,device_id) IN (
        SELECT user_id,device_id FROM user_presence
        WHERE seen_at<statement_timestamp()-interval '1 day' ORDER BY seen_at
        LIMIT 100 FOR UPDATE SKIP LOCKED);
$$;

CREATE FUNCTION public.forget_access_groups() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    DELETE FROM individual_grants WHERE user_id=NEW.user_id;
    WITH previous AS (
        DELETE FROM access_group_members WHERE user_id=NEW.user_id RETURNING group_id
    )
    UPDATE access_groups SET revision=revision+1,updated_at=clock_timestamp()
    WHERE group_id IN (SELECT group_id FROM previous);
    RETURN NULL;
END $$;

CREATE FUNCTION public.forget_avatar() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    DELETE FROM account_avatars WHERE user_id=NEW.user_id;
    RETURN NULL;
END $$;

CREATE FUNCTION public.forget_job_records() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $$
BEGIN
    DELETE FROM hidden_job_records WHERE user_id=NEW.user_id;
    RETURN NULL;
END $$;

CREATE FUNCTION public.initialize_group_limits() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    INSERT INTO access_group_limits
        (group_id, device_limit, playback_limit, download_limit, download_seconds,
         scan_queue, transcode_queue, sync_batch, admin_batch)
    SELECT NEW.group_id, device_limit, playback_limit, download_limit, download_seconds,
           scan_queue, transcode_queue, sync_batch, admin_batch
    FROM access_groups JOIN access_group_limits USING (group_id) WHERE is_default;
    RETURN NEW;
END $$;

CREATE FUNCTION public.lock_catalog_batch_actor(actor_id uuid, library uuid) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $$
BEGIN
    PERFORM 1 FROM users WHERE user_id=actor_id AND disabled_at IS NULL AND erased_at IS NULL
        FOR NO KEY UPDATE;
    IF NOT FOUND THEN RETURN false; END IF;
    RETURN EXISTS (SELECT FROM users u JOIN library_grants g USING(user_id)
                  WHERE u.user_id=actor_id
                    AND (u.is_operator OR u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())
                    AND g.library_id=library AND COALESCE(g.can_edit,g.can_manage));
END $$;

CREATE FUNCTION public.maintain_reader_email_outbox() RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $$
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

CREATE FUNCTION public.release_download_group() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    DELETE FROM download_leases d USING media_versions v, catalog_items i
    WHERE d.version_id=v.version_id AND v.item_id=i.item_id
      AND d.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    RETURN NULL;
END $$;

CREATE FUNCTION public.release_hidden_item() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    UPDATE playback_sessions SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
        WHERE item_id=NEW.item_id AND NOT closed;
    DELETE FROM download_leases d USING media_versions v
        WHERE d.version_id=v.version_id AND v.item_id=NEW.item_id;
    RETURN NULL;
END $$;

CREATE FUNCTION public.release_restricted_library() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    IF TG_OP='DELETE' OR NOT NEW.can_read OR NOT COALESCE(NEW.can_play,true) THEN
        UPDATE playback_sessions s SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
        FROM catalog_items i WHERE s.item_id=i.item_id AND NOT s.closed
          AND s.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    END IF;
    IF TG_OP='UPDATE' AND NOT NEW.can_read THEN
        DELETE FROM library_downloaders WHERE user_id=OLD.user_id AND library_id=OLD.library_id;
    END IF;
    RETURN NULL;
END $$;

CREATE FUNCTION public.remove_invitation_records(whole_batch uuid, codes uuid[]) RETURNS bigint
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public', 'pg_temp'
    AS $$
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

CREATE FUNCTION public.reserve_legacy_login_name() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    IF EXISTS (SELECT FROM users WHERE legacy_name_collision
               AND username COLLATE library_name_order = NEW.username) THEN
        RETURN NULL;
    END IF;
    RETURN NEW;
END $$;

CREATE FUNCTION public.routine_account_event(kind text) RETURNS boolean
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    AS $$
    SELECT kind IN ('signed_in','signed_out','device_revoked','devices_removed','email_challenge',
                    'job_submitted','catalog_batch_item_saved','feedback_reviewed')
$$;

CREATE FUNCTION public.run_account_export() RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'public'
    AS $$
DECLARE
    job account_exports%ROWTYPE;
    output bytea;
    continuation jsonb;
    page_limit integer := 2000;
BEGIN
    SELECT e.* INTO job FROM account_exports e
        WHERE e.expires_at>statement_timestamp() AND e.size_bytes IS NULL AND e.error IS NULL
        ORDER BY e.created_at,e.user_id LIMIT 1 FOR UPDATE SKIP LOCKED;
    IF NOT FOUND THEN RETURN false; END IF;
    LOOP
        WITH progress AS MATERIALIZED (
            SELECT item_id,revision,position FROM user_progress WHERE user_id=job.user_id
                AND NOT (job.cursor_state ? 'progress_done')
                AND (NOT (job.cursor_state ? 'progress') OR item_id>(job.cursor_state->>'progress')::uuid)
                ORDER BY item_id LIMIT page_limit+1
        ), bookmarks AS MATERIALIZED (
            SELECT bookmark_id,item_id,revision,position,note,updated_at FROM user_bookmarks WHERE user_id=job.user_id
                AND NOT (job.cursor_state ? 'bookmarks_done')
                AND (NOT (job.cursor_state ? 'bookmarks') OR bookmark_id>(job.cursor_state->>'bookmarks')::uuid)
                ORDER BY bookmark_id LIMIT page_limit+1
        ), history AS MATERIALIZED (
            SELECT item_id,entry,listened_ms,committed_at,event_id FROM playback_events
                WHERE user_id=job.user_id AND entry IS NOT NULL AND NOT (job.cursor_state ? 'history_done')
                AND (NOT (job.cursor_state ? 'history') OR event_id>(job.cursor_state->>'history')::uuid)
                ORDER BY event_id LIMIT page_limit+1
        ), boundaries AS (
            SELECT
                (SELECT item_id FROM progress ORDER BY item_id LIMIT 1 OFFSET page_limit-1) AS progress_cut,
                (SELECT bookmark_id FROM bookmarks ORDER BY bookmark_id LIMIT 1 OFFSET page_limit-1) AS bookmark_cut,
                (SELECT event_id FROM history ORDER BY event_id LIMIT 1 OFFSET page_limit-1) AS history_cut,
                (SELECT count(*)>page_limit FROM progress) AS more_progress,
                (SELECT count(*)>page_limit FROM bookmarks) AS more_bookmarks,
                (SELECT count(*)>page_limit FROM history) AS more_history
        )
        SELECT convert_to(jsonb_build_object('format_version',1,'user_id',job.user_id,
            'page_number',job.page_number,'has_more',more_progress OR more_bookmarks OR more_history,
            'progress',COALESCE((SELECT jsonb_agg(to_jsonb(p) ORDER BY item_id) FROM progress p
                WHERE NOT more_progress OR p.item_id<=progress_cut),'[]'),
            'bookmarks',COALESCE((SELECT jsonb_agg(to_jsonb(b) ORDER BY bookmark_id) FROM bookmarks b
                WHERE NOT more_bookmarks OR b.bookmark_id<=bookmark_cut),'[]'),
            'history',COALESCE((SELECT jsonb_agg(to_jsonb(h) ORDER BY committed_at,event_id) FROM history h
                WHERE NOT more_history OR h.event_id<=history_cut),'[]')
        )::text,'UTF8'), CASE WHEN more_progress OR more_bookmarks OR more_history THEN
            (CASE WHEN more_progress THEN jsonb_build_object('progress',progress_cut) ELSE '{"progress_done":true}' END)
            || (CASE WHEN more_bookmarks THEN jsonb_build_object('bookmarks',bookmark_cut) ELSE '{"bookmarks_done":true}' END)
            || (CASE WHEN more_history THEN jsonb_build_object('history',history_cut) ELSE '{"history_done":true}' END)
        END INTO output,continuation FROM boundaries;
        EXIT WHEN octet_length(output)<=16777216 OR page_limit=1;
        page_limit := greatest(1,page_limit/2);
    END LOOP;
    IF octet_length(output)>16777216 THEN
        UPDATE account_exports SET error='record_limit' WHERE export_id=job.export_id;
    ELSE
        INSERT INTO account_export_chunks(export_id,chunk_index,data)
        SELECT job.export_id,n,substring(output FROM n*65536+1 FOR 65536)
            FROM generate_series(0,(octet_length(output)-1)/65536) n;
        UPDATE account_exports SET size_bytes=octet_length(output),next_cursor_state=continuation
            WHERE export_id=job.export_id;
    END IF;
    RETURN true;
END $$;

CREATE FUNCTION public.stamp_confirmed_progress() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    NEW.last_confirmed_at = statement_timestamp();
    RETURN NEW;
END $$;

CREATE FUNCTION public.sync_item_publication() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'public'
    AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.publication='published' THEN
            IF NEW.hidden THEN
                NEW.publication='hidden';
            ELSIF (SELECT review_new_items FROM libraries WHERE library_id=NEW.library_id) THEN
                NEW.publication='draft';
            END IF;
        END IF;
    ELSIF NEW.publication=OLD.publication AND NEW.hidden<>OLD.hidden THEN
        NEW.publication=CASE WHEN NEW.hidden THEN 'hidden' ELSE 'published' END;
    END IF;
    NEW.hidden=NEW.publication<>'published';
    RETURN NEW;
END $$;

CREATE TABLE public.abs_import_batches (
    batch_id uuid NOT NULL,
    source_instance uuid NOT NULL,
    plan_sha256 bytea NOT NULL,
    retry_of uuid,
    state text NOT NULL,
    started_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    ended_at timestamp with time zone,
    CONSTRAINT abs_import_batches_plan_sha256_check CHECK ((octet_length(plan_sha256) = 32)),
    CONSTRAINT abs_import_batches_state_check CHECK ((state = ANY (ARRAY['running'::text, 'interrupted'::text, 'partial'::text, 'complete'::text])))
);

CREATE TABLE public.abs_import_items (
    source_instance uuid NOT NULL,
    source_item uuid NOT NULL,
    source_library uuid NOT NULL,
    source_media uuid NOT NULL,
    item_id uuid NOT NULL,
    first_version uuid NOT NULL,
    last_version uuid NOT NULL,
    last_folder uuid NOT NULL,
    last_source_path text NOT NULL,
    last_scan_ms bigint NOT NULL,
    last_fingerprint bytea NOT NULL,
    last_track_paths jsonb,
    metadata_revision bigint DEFAULT 1 NOT NULL,
    CONSTRAINT abs_import_items_last_fingerprint_check CHECK ((octet_length(last_fingerprint) = 32)),
    CONSTRAINT abs_import_items_last_scan_ms_check CHECK ((last_scan_ms > 0)),
    CONSTRAINT abs_import_items_last_track_paths_check CHECK ((jsonb_typeof(last_track_paths) = 'array'::text)),
    CONSTRAINT abs_import_items_metadata_revision_check CHECK ((metadata_revision > 0))
);

CREATE TABLE public.abs_import_libraries (
    source_instance uuid NOT NULL,
    source_library uuid NOT NULL,
    target_library uuid NOT NULL
);

CREATE TABLE public.abs_import_listening (
    source_instance uuid NOT NULL,
    source_user uuid NOT NULL,
    source_item uuid NOT NULL,
    kind text NOT NULL,
    source_key text NOT NULL,
    source_version uuid,
    source_record_id uuid,
    target_bookmark uuid,
    source_updated_ms bigint,
    source_book_ms bigint,
    listened_ms bigint,
    result text NOT NULL,
    corrected_from_ms bigint,
    CONSTRAINT abs_import_listening_check CHECK (((corrected_from_ms IS NULL) OR ((kind = 'bookmark'::text) AND (result = 'imported'::text) AND (corrected_from_ms >= 0) AND (source_book_ms IS NOT NULL) AND (corrected_from_ms <> source_book_ms)))),
    CONSTRAINT abs_import_listening_kind_check CHECK ((kind = ANY (ARRAY['progress'::text, 'bookmark'::text, 'history'::text]))),
    CONSTRAINT abs_import_listening_listened_ms_check CHECK ((listened_ms >= 0)),
    CONSTRAINT abs_import_listening_result_check CHECK ((result = ANY (ARRAY['imported'::text, 'preserved'::text])))
);

CREATE TABLE public.abs_import_locations (
    source_instance uuid NOT NULL,
    source_item uuid NOT NULL,
    batch_id uuid NOT NULL,
    source_folder uuid NOT NULL,
    source_path text NOT NULL,
    track_paths jsonb NOT NULL,
    source_version bytea NOT NULL
);

CREATE TABLE public.abs_import_pending_tracks (
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    active boolean NOT NULL,
    CONSTRAINT abs_import_pending_tracks_sha256_check CHECK ((octet_length(sha256) = 32)),
    CONSTRAINT abs_import_pending_tracks_size_bytes_check CHECK ((size_bytes > 0))
);

CREATE TABLE public.abs_import_results (
    batch_id uuid NOT NULL,
    source_item uuid NOT NULL,
    outcome text NOT NULL,
    reason text NOT NULL,
    listening_issues jsonb DEFAULT '[]'::jsonb NOT NULL,
    CONSTRAINT abs_import_results_outcome_check CHECK ((outcome = ANY (ARRAY['added'::text, 'updated'::text, 'reused'::text, 'skipped'::text, 'conflict'::text, 'failed'::text])))
);

CREATE TABLE public.abs_import_users (
    source_instance uuid NOT NULL,
    source_user uuid NOT NULL,
    target_user uuid
);

CREATE TABLE public.abs_import_versions (
    source_instance uuid NOT NULL,
    source_item uuid NOT NULL,
    source_version bytea NOT NULL,
    version_id uuid NOT NULL,
    tracks jsonb NOT NULL,
    CONSTRAINT abs_import_versions_source_version_check CHECK ((octet_length(source_version) = 32))
);

CREATE TABLE public.access_group_limits (
    group_id uuid NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    device_limit integer NOT NULL,
    playback_limit integer NOT NULL,
    download_limit integer NOT NULL,
    download_seconds integer NOT NULL,
    scan_queue integer NOT NULL,
    transcode_queue integer NOT NULL,
    sync_batch integer NOT NULL,
    admin_batch integer NOT NULL,
    CONSTRAINT access_group_limits_admin_batch_check CHECK (((admin_batch >= 1) AND (admin_batch <= 50))),
    CONSTRAINT access_group_limits_device_limit_check CHECK (((device_limit >= 1) AND (device_limit <= 100))),
    CONSTRAINT access_group_limits_download_limit_check CHECK (((download_limit >= 1) AND (download_limit <= 20))),
    CONSTRAINT access_group_limits_download_seconds_check CHECK (((download_seconds >= 10) AND (download_seconds <= 1800))),
    CONSTRAINT access_group_limits_playback_limit_check CHECK (((playback_limit >= 1) AND (playback_limit <= 100))),
    CONSTRAINT access_group_limits_revision_check CHECK ((revision > 0)),
    CONSTRAINT access_group_limits_scan_queue_check CHECK (((scan_queue >= 1) AND (scan_queue <= 1000))),
    CONSTRAINT access_group_limits_sync_batch_check CHECK (((sync_batch >= 1) AND (sync_batch <= 100))),
    CONSTRAINT access_group_limits_transcode_queue_check CHECK (((transcode_queue >= 1) AND (transcode_queue <= 1000)))
);

CREATE TABLE public.access_group_members (
    group_id uuid NOT NULL,
    user_id uuid NOT NULL
);

CREATE TABLE public.access_group_rights (
    group_id uuid NOT NULL,
    library_id uuid NOT NULL,
    can_read boolean NOT NULL,
    can_play boolean NOT NULL,
    can_download boolean NOT NULL,
    can_edit boolean NOT NULL,
    can_manage boolean NOT NULL,
    can_publish boolean NOT NULL,
    CONSTRAINT access_group_rights_check CHECK ((can_read OR ((NOT can_play) AND (NOT can_download)))),
    CONSTRAINT access_group_rights_check1 CHECK ((can_read OR can_edit OR can_manage OR can_publish))
);

CREATE TABLE public.access_groups (
    group_id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    retired_at timestamp with time zone,
    is_default boolean DEFAULT false NOT NULL,
    CONSTRAINT access_groups_description_check CHECK ((char_length(description) <= 256)),
    CONSTRAINT access_groups_name_check CHECK (((char_length(btrim(name)) >= 1) AND (char_length(btrim(name)) <= 64))),
    CONSTRAINT access_groups_revision_check CHECK ((revision > 0)),
    CONSTRAINT default_group_active CHECK (((NOT is_default) OR (retired_at IS NULL)))
);

CREATE TABLE public.account_avatars (
    user_id uuid NOT NULL,
    avatar_id uuid DEFAULT gen_random_uuid() NOT NULL,
    jpeg bytea NOT NULL,
    CONSTRAINT account_avatars_jpeg_check CHECK (((octet_length(jpeg) >= 1) AND (octet_length(jpeg) <= 131072)))
);

CREATE TABLE public.account_events (
    event_id bigint NOT NULL,
    subject uuid,
    actor uuid,
    action text NOT NULL,
    details jsonb DEFAULT '{}'::jsonb NOT NULL,
    occurred_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    hidden_from_subject boolean DEFAULT false NOT NULL,
    hidden_from_audit boolean DEFAULT false NOT NULL
);

ALTER TABLE public.account_events ALTER COLUMN event_id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME public.account_events_event_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE public.account_export_chunks (
    export_id uuid NOT NULL,
    chunk_index integer NOT NULL,
    data bytea NOT NULL,
    CONSTRAINT account_export_chunks_chunk_index_check CHECK (((chunk_index >= 0) AND (chunk_index <= 255))),
    CONSTRAINT account_export_chunks_data_check CHECK (((octet_length(data) >= 1) AND (octet_length(data) <= 65536)))
);

CREATE TABLE public.account_exports (
    user_id uuid NOT NULL,
    export_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    expires_at timestamp with time zone DEFAULT (statement_timestamp() + '01:00:00'::interval) NOT NULL,
    size_bytes integer,
    error text,
    previous_id uuid,
    page_number bigint DEFAULT 1 NOT NULL,
    cursor_state jsonb DEFAULT '{}'::jsonb NOT NULL,
    next_cursor_state jsonb,
    CONSTRAINT account_exports_error_check CHECK ((error = 'record_limit'::text)),
    CONSTRAINT account_exports_page_number_check CHECK ((page_number > 0)),
    CONSTRAINT account_exports_size_bytes_check CHECK (((size_bytes >= 1) AND (size_bytes <= 16777216)))
);

CREATE TABLE public.account_tokens (
    token_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    purpose text NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    CONSTRAINT account_tokens_purpose_check CHECK ((purpose = ANY (ARRAY['password'::text, 'enrollment'::text, 'recovery'::text]))),
    CONSTRAINT account_tokens_token_hash_check CHECK ((octet_length(token_hash) = 32))
);

CREATE TABLE public.download_leases (
    user_id uuid NOT NULL,
    device_id uuid NOT NULL,
    version_id uuid NOT NULL,
    expires_at timestamp with time zone NOT NULL
);

CREATE TABLE public.download_transfers (
    request_id uuid NOT NULL,
    edge_id text NOT NULL,
    boot_id uuid NOT NULL,
    worker_pid integer NOT NULL,
    worker_start bigint NOT NULL,
    user_id uuid NOT NULL,
    device_id uuid NOT NULL,
    version_id uuid NOT NULL,
    full_bytes bigint,
    CONSTRAINT download_transfers_full_bytes_check CHECK ((full_bytes > 0)),
    CONSTRAINT download_transfers_worker_pid_check CHECK ((worker_pid > 0)),
    CONSTRAINT download_transfers_worker_start_check CHECK ((worker_start >= 0))
);

CREATE VIEW public.active_account_downloads AS
 SELECT download_leases.user_id,
    download_leases.device_id,
    download_leases.version_id
   FROM public.download_leases
  WHERE (download_leases.expires_at > statement_timestamp())
UNION
 SELECT download_transfers.user_id,
    download_transfers.device_id,
    download_transfers.version_id
   FROM public.download_transfers;

CREATE TABLE public.administrator_initialization (
    singleton boolean DEFAULT true NOT NULL,
    initialized_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT administrator_initialization_singleton_check CHECK (singleton)
);

CREATE TABLE public.archived_playback_receipts (
    user_id uuid NOT NULL,
    batch_id uuid NOT NULL,
    device_id uuid NOT NULL,
    item_id uuid NOT NULL,
    archived_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL
);

CREATE TABLE public.audit_policy (
    singleton boolean DEFAULT true NOT NULL,
    routine_days integer DEFAULT 30 NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    CONSTRAINT audit_policy_revision_check CHECK ((revision > 0)),
    CONSTRAINT audit_policy_routine_days_check CHECK ((routine_days = ANY (ARRAY[7, 14, 30, 60, 90, 180]))),
    CONSTRAINT audit_policy_singleton_check CHECK (singleton)
);

CREATE TABLE public.auth_budgets (
    lane text NOT NULL,
    bucket integer NOT NULL,
    window_start bigint NOT NULL,
    attempts integer NOT NULL,
    CONSTRAINT auth_budgets_attempts_check CHECK ((attempts > 0)),
    CONSTRAINT auth_budgets_bucket_check CHECK (((bucket >= 0) AND (bucket <= 65536))),
    CONSTRAINT auth_budgets_lane_check CHECK ((lane = ANY (ARRAY['login'::text, 'join'::text, 'recover'::text, 'enroll'::text, 'invite'::text, 'signup_email'::text])))
);

CREATE VIEW public.automatic_scan_limits AS
 SELECT access_group_limits.scan_queue
   FROM (public.access_groups
     JOIN public.access_group_limits USING (group_id))
  WHERE access_groups.is_default;

CREATE TABLE public.builtin_plugins (
    id text NOT NULL,
    enabled boolean DEFAULT false NOT NULL
);

CREATE TABLE public.catalog_batch_previews (
    preview_id uuid DEFAULT gen_random_uuid() NOT NULL,
    actor uuid NOT NULL,
    library_id uuid NOT NULL,
    snapshot jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    job_id uuid
);

CREATE TABLE public.catalog_batch_results (
    job_id uuid NOT NULL,
    item_id uuid NOT NULL,
    expected_revision bigint NOT NULL,
    revision bigint,
    state text NOT NULL,
    generation bigint NOT NULL,
    CONSTRAINT catalog_batch_results_state_check CHECK ((state = ANY (ARRAY['saved'::text, 'revision_conflict'::text, 'authorization_changed'::text])))
);

CREATE TABLE public.catalog_items (
    item_id uuid DEFAULT gen_random_uuid() NOT NULL,
    library_id uuid NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    title text NOT NULL,
    title_key text NOT NULL COLLATE pg_catalog."C",
    search_fields text[] NOT NULL,
    metadata jsonb NOT NULL,
    overrides jsonb DEFAULT '{}'::jsonb NOT NULL,
    availability text NOT NULL,
    version_id uuid,
    cover_id uuid,
    hidden boolean DEFAULT false NOT NULL,
    discovery_document text GENERATED ALWAYS AS (public.discovery_document(search_fields)) STORED COLLATE pg_catalog."C",
    discovery_title text GENERATED ALWAYS AS (public.discovery_title(title_key)) STORED COLLATE pg_catalog."C",
    work_id uuid DEFAULT gen_random_uuid() NOT NULL,
    publication text DEFAULT 'published'::text NOT NULL,
    snapshot_only boolean DEFAULT false NOT NULL,
    CONSTRAINT catalog_items_availability_check CHECK ((availability = ANY (ARRAY['available'::text, 'processing'::text, 'unavailable'::text]))),
    CONSTRAINT catalog_items_check CHECK (((cover_id IS NULL) OR (version_id IS NOT NULL))),
    CONSTRAINT catalog_items_publication_check CHECK ((publication = ANY (ARRAY['draft'::text, 'published'::text, 'hidden'::text, 'removed'::text]))),
    CONSTRAINT catalog_items_revision_check CHECK (((revision >= 1) AND (revision <= '9007199254740991'::bigint))),
    CONSTRAINT catalog_items_title_check CHECK (((char_length(title) >= 1) AND (char_length(title) <= 512))),
    CONSTRAINT item_publication_reader_gate CHECK ((hidden = (publication <> 'published'::text)))
);

CREATE TABLE public.catalog_receipts (
    user_id uuid NOT NULL,
    device_id uuid NOT NULL,
    operation text NOT NULL,
    target text NOT NULL,
    key text NOT NULL,
    request_sha256 bytea NOT NULL,
    response jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT catalog_receipts_request_sha256_check CHECK ((octet_length(request_sha256) = 32))
);

CREATE TABLE public.credential_families (
    family_id uuid DEFAULT gen_random_uuid() NOT NULL,
    device_id uuid NOT NULL,
    transport public.credential_transport NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    revoked_at timestamp with time zone,
    second_factor boolean DEFAULT false NOT NULL,
    CONSTRAINT credential_families_check CHECK ((revoked_at >= created_at)),
    CONSTRAINT credential_families_check1 CHECK (((expires_at > created_at) AND (expires_at <= (created_at + '30 days'::interval))))
);

CREATE TABLE public.credentials (
    access_hash bytea NOT NULL,
    refresh_hash bytea NOT NULL,
    family_id uuid NOT NULL,
    issued_at timestamp with time zone DEFAULT now() NOT NULL,
    access_expires_at timestamp with time zone NOT NULL,
    consumed_at timestamp with time zone,
    CONSTRAINT credentials_access_hash_check CHECK ((octet_length(access_hash) = 32)),
    CONSTRAINT credentials_check CHECK ((access_expires_at > issued_at)),
    CONSTRAINT credentials_check1 CHECK ((consumed_at >= issued_at)),
    CONSTRAINT credentials_refresh_hash_check CHECK ((octet_length(refresh_hash) = 32))
);

CREATE TABLE public.derived_files (
    file_id uuid NOT NULL,
    job_id uuid NOT NULL,
    generation bigint NOT NULL,
    kind text NOT NULL,
    track_id uuid,
    origin_ms bigint DEFAULT 0 NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    superseded_at timestamp with time zone,
    CONSTRAINT derived_files_check CHECK (((kind = 'artifacts'::text) = (track_id IS NOT NULL))),
    CONSTRAINT derived_files_kind_check CHECK ((kind = ANY (ARRAY['artifacts'::text, 'manifests'::text, 'segments'::text]))),
    CONSTRAINT derived_files_origin_ms_check CHECK ((origin_ms >= 0)),
    CONSTRAINT derived_files_sha256_check CHECK ((octet_length(sha256) = 32)),
    CONSTRAINT derived_files_size_bytes_check CHECK ((size_bytes > 0))
);

CREATE TABLE public.derived_outputs (
    job_id uuid NOT NULL,
    cache_key bytea NOT NULL,
    snapshot_id uuid,
    coverage_ms bigint DEFAULT 0 NOT NULL,
    used_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    detached boolean DEFAULT false NOT NULL,
    retired_at timestamp with time zone,
    CONSTRAINT derived_outputs_cache_key_check CHECK ((octet_length(cache_key) = 32)),
    CONSTRAINT derived_outputs_coverage_ms_check CHECK ((coverage_ms >= 0))
);

CREATE TABLE public.derived_staging (
    job_id uuid NOT NULL,
    generation bigint NOT NULL,
    reserved_bytes bigint NOT NULL,
    reserved_files integer NOT NULL,
    CONSTRAINT derived_staging_reserved_bytes_check CHECK ((reserved_bytes > 0)),
    CONSTRAINT derived_staging_reserved_files_check CHECK ((reserved_files > 0))
);

CREATE TABLE public.derived_usage (
    singleton boolean DEFAULT true NOT NULL,
    published_bytes bigint DEFAULT 0 NOT NULL,
    published_files bigint DEFAULT 0 NOT NULL,
    staged_bytes bigint DEFAULT 0 NOT NULL,
    staged_files bigint DEFAULT 0 NOT NULL,
    CONSTRAINT derived_usage_published_bytes_check CHECK ((published_bytes >= 0)),
    CONSTRAINT derived_usage_published_files_check CHECK ((published_files >= 0)),
    CONSTRAINT derived_usage_singleton_check CHECK (singleton),
    CONSTRAINT derived_usage_staged_bytes_check CHECK ((staged_bytes >= 0)),
    CONSTRAINT derived_usage_staged_files_check CHECK ((staged_files >= 0))
);

CREATE TABLE public.devices (
    device_id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    name text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    revoked_at timestamp with time zone,
    plugin_id text,
    removed_at timestamp with time zone,
    CONSTRAINT devices_check CHECK ((revoked_at >= created_at)),
    CONSTRAINT devices_check1 CHECK (((removed_at IS NULL) OR (revoked_at IS NOT NULL))),
    CONSTRAINT devices_name_check CHECK (((char_length(name) >= 1) AND (char_length(name) <= 128)))
);

CREATE TABLE public.feedback (
    feedback_id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    item_id uuid,
    message text NOT NULL,
    created_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    source text DEFAULT 'legacy'::text NOT NULL,
    category text DEFAULT 'general'::text NOT NULL,
    media_version_id uuid,
    error_code text,
    related_request_id uuid,
    status text DEFAULT 'open'::text NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    reply text,
    updated_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    job_id uuid,
    reader_hidden_revision bigint,
    admin_hidden_revision bigint,
    CONSTRAINT feedback_category_check CHECK ((category = ANY (ARRAY['playback'::text, 'metadata'::text, 'dispute'::text, 'general'::text]))),
    CONSTRAINT feedback_check CHECK (((media_version_id IS NULL) OR (item_id IS NOT NULL))),
    CONSTRAINT feedback_error_code_check CHECK ((error_code ~ '^[A-Z][A-Z0-9_]{0,63}$'::text)),
    CONSTRAINT feedback_message_check CHECK (((char_length(message) >= 1) AND (char_length(message) <= 2000))),
    CONSTRAINT feedback_reply_check CHECK (((char_length(reply) >= 1) AND (char_length(reply) <= 2000))),
    CONSTRAINT feedback_source_check CHECK ((source = ANY (ARRAY['legacy'::text, 'personal'::text, 'detail'::text, 'player'::text]))),
    CONSTRAINT feedback_status_check CHECK ((status = ANY (ARRAY['open'::text, 'working'::text, 'resolved'::text])))
);

CREATE TABLE public.feedback_notifications (
    notification_id uuid DEFAULT gen_random_uuid() NOT NULL,
    feedback_id uuid NOT NULL,
    user_id uuid NOT NULL,
    feedback_revision bigint NOT NULL,
    status text NOT NULL,
    created_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    read_at timestamp with time zone,
    dismissed boolean DEFAULT false NOT NULL,
    CONSTRAINT feedback_notifications_status_check CHECK ((status = ANY (ARRAY['open'::text, 'working'::text, 'resolved'::text])))
);

CREATE TABLE public.geetest_receipts (
    digest bytea NOT NULL,
    expires_at timestamp with time zone DEFAULT (statement_timestamp() + '01:00:00'::interval) NOT NULL,
    upload_hash bytea,
    upload_until timestamp with time zone,
    CONSTRAINT geetest_receipts_digest_check CHECK ((octet_length(digest) = 32)),
    CONSTRAINT geetest_receipts_upload_hash_check CHECK ((octet_length(upload_hash) = 32))
);

CREATE TABLE public.geetest_settings (
    singleton boolean DEFAULT true NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    enabled boolean DEFAULT false NOT NULL,
    policy jsonb NOT NULL,
    profiles jsonb DEFAULT '{}'::jsonb NOT NULL,
    CONSTRAINT geetest_settings_policy_check CHECK ((jsonb_typeof(policy) = 'object'::text)),
    CONSTRAINT geetest_settings_profiles_check CHECK ((jsonb_typeof(profiles) = 'object'::text)),
    CONSTRAINT geetest_settings_revision_check CHECK ((revision > 0)),
    CONSTRAINT geetest_settings_singleton_check CHECK (singleton)
);

CREATE TABLE public.hidden_job_records (
    user_id uuid NOT NULL,
    job_id uuid NOT NULL
);

CREATE TABLE public.individual_grants (
    user_id uuid NOT NULL,
    library_id uuid NOT NULL,
    assigned boolean NOT NULL,
    can_read boolean NOT NULL,
    can_play boolean,
    can_download boolean NOT NULL,
    can_edit boolean,
    can_manage boolean NOT NULL,
    can_publish boolean,
    CONSTRAINT individual_grants_check CHECK (((NOT can_download) OR can_read))
);

CREATE TABLE public.invitations (
    invite_id uuid DEFAULT gen_random_uuid() NOT NULL,
    token_hash bytea NOT NULL,
    created_by uuid NOT NULL,
    created_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    legacy_until timestamp with time zone,
    library_id uuid,
    can_download boolean NOT NULL,
    max_uses integer NOT NULL,
    uses integer DEFAULT 0 NOT NULL,
    revoked_at timestamp with time zone,
    membership_days integer,
    group_id uuid,
    batch_id uuid NOT NULL,
    "position" bigint DEFAULT 1 NOT NULL,
    CONSTRAINT invitations_can_download_check CHECK ((NOT can_download)),
    CONSTRAINT invitations_check CHECK ((legacy_until > created_at)),
    CONSTRAINT invitations_check1 CHECK (((NOT can_download) OR (library_id IS NOT NULL))),
    CONSTRAINT invitations_check2 CHECK (((uses >= 0) AND (uses <= max_uses))),
    CONSTRAINT invitations_check3 CHECK (((group_id IS NULL) OR (library_id IS NULL))),
    CONSTRAINT invitations_max_uses_check CHECK (((max_uses >= 1) AND (max_uses <= 1000))),
    CONSTRAINT invitations_membership_days_check CHECK (((membership_days >= 1) AND (membership_days <= 3650))),
    CONSTRAINT invitations_position_check CHECK (("position" > 0)),
    CONSTRAINT invitations_token_hash_check CHECK ((octet_length(token_hash) = 32))
);

CREATE TABLE public.invite_batches (
    batch_id uuid NOT NULL,
    created_by uuid NOT NULL,
    created_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    quantity bigint NOT NULL,
    generated bigint DEFAULT 0 NOT NULL,
    library_id uuid,
    group_id uuid,
    group_revision bigint,
    membership_days integer,
    cancelled_at timestamp with time zone,
    CONSTRAINT invite_batches_check CHECK (((generated >= 0) AND (generated <= quantity))),
    CONSTRAINT invite_batches_check1 CHECK (((library_id IS NULL) OR (group_id IS NULL))),
    CONSTRAINT invite_batches_membership_days_check CHECK (((membership_days >= 1) AND (membership_days <= 3650))),
    CONSTRAINT invite_batches_note_check CHECK ((length(note) <= 64)),
    CONSTRAINT invite_batches_quantity_check CHECK ((quantity > 0))
);

CREATE VIEW public.invite_state WITH (security_invoker='true') AS
 SELECT invite_id,
    token_hash,
    created_by,
    created_at,
    legacy_until,
    library_id,
    can_download,
    max_uses,
    uses,
    revoked_at,
    membership_days,
    group_id,
    batch_id,
    "position",
        CASE
            WHEN (uses >= max_uses) THEN 'used'::text
            WHEN ((revoked_at IS NOT NULL) OR (legacy_until <= statement_timestamp())) THEN 'revoked'::text
            ELSE 'active'::text
        END AS status
   FROM public.invitations i;

CREATE TABLE public.item_entities (
    item_id uuid NOT NULL,
    entity_id uuid NOT NULL,
    volume integer,
    volume_manual boolean DEFAULT false NOT NULL,
    CONSTRAINT item_entities_volume_check CHECK (((volume >= 1) AND (volume <= 1000000)))
);

CREATE TABLE public.legacy_snapshot_fault_history (
    version_id uuid NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    observed_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    request_id uuid,
    error_code text NOT NULL,
    archived_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT version_snapshot_faults_error_code_check CHECK ((error_code = ANY (ARRAY['MEDIA_UNAVAILABLE'::text, 'MEDIA_GONE'::text])))
);

CREATE TABLE public.libraries (
    library_id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    availability text DEFAULT 'unknown'::text NOT NULL,
    review_new_items boolean DEFAULT false NOT NULL,
    metadata_precedence text[] DEFAULT ARRAY['folderStructure'::text, 'audioMetatags'::text, 'nfoFile'::text, 'txtFiles'::text, 'opfFile'::text, 'absMetadata'::text] NOT NULL,
    parse_subtitle boolean DEFAULT false NOT NULL,
    CONSTRAINT libraries_availability_check CHECK ((availability = ANY (ARRAY['online'::text, 'degraded'::text, 'offline'::text, 'unknown'::text]))),
    CONSTRAINT libraries_name_check CHECK (((char_length(name) >= 1) AND (char_length(name) <= 256))),
    CONSTRAINT library_metadata_sources CHECK (((array_ndims(metadata_precedence) = 1) AND (cardinality(metadata_precedence) = 6) AND (metadata_precedence @> ARRAY['folderStructure'::text, 'audioMetatags'::text, 'nfoFile'::text, 'txtFiles'::text, 'opfFile'::text, 'absMetadata'::text])))
);

COMMENT ON COLUMN public.libraries.parse_subtitle IS 'Historical 0043 setting. Only site_rules.scanner_parse_subtitle is used by scans.';

CREATE TABLE public.library_downloaders (
    user_id uuid NOT NULL,
    library_id uuid NOT NULL
);

CREATE TABLE public.library_grants (
    user_id uuid NOT NULL,
    library_id uuid NOT NULL,
    can_read boolean DEFAULT false NOT NULL,
    can_download boolean DEFAULT false NOT NULL,
    can_manage boolean DEFAULT false NOT NULL,
    can_play boolean,
    can_edit boolean,
    can_publish boolean,
    CONSTRAINT library_grants_can_download_check CHECK ((NOT can_download))
);

CREATE TABLE public.library_roots (
    root_id uuid DEFAULT gen_random_uuid() NOT NULL,
    library_id uuid NOT NULL,
    absolute_path text NOT NULL,
    device text NOT NULL,
    inode text NOT NULL,
    marker uuid NOT NULL,
    trust_local_moves boolean DEFAULT false NOT NULL,
    generation bigint DEFAULT 0 NOT NULL,
    availability text DEFAULT 'unknown'::text NOT NULL,
    reconciled_at timestamp with time zone,
    configured_at timestamp with time zone DEFAULT now() NOT NULL,
    scan_coverage text DEFAULT 'unknown'::text NOT NULL,
    marker_root text,
    detached_at timestamp with time zone,
    CONSTRAINT library_roots_absolute_path_check CHECK (("left"(absolute_path, 1) = '/'::text)),
    CONSTRAINT library_roots_availability_check CHECK ((availability = ANY (ARRAY['unknown'::text, 'online'::text, 'offline'::text]))),
    CONSTRAINT library_roots_check CHECK (((marker_root IS NULL) OR (("left"(marker_root, 1) = '/'::text) AND (marker_root <> '/'::text) AND starts_with(absolute_path, (marker_root || '/'::text))))),
    CONSTRAINT library_roots_generation_check CHECK ((generation >= 0)),
    CONSTRAINT library_roots_scan_coverage_check CHECK ((scan_coverage = ANY (ARRAY['unknown'::text, 'complete'::text, 'interrupted'::text])))
);

CREATE TABLE public.mail_templates (
    kind text NOT NULL,
    subject text NOT NULL,
    body text NOT NULL,
    CONSTRAINT mail_templates_body_check CHECK (((char_length(body) >= 1) AND (char_length(body) <= 4000))),
    CONSTRAINT mail_templates_kind_check CHECK ((kind = ANY (ARRAY['signup'::text, 'verify'::text, 'welcome'::text, 'renewed'::text, 'expiring'::text, 'expired'::text, 'grace_ending'::text, 'feedback'::text, 'test'::text]))),
    CONSTRAINT mail_templates_subject_check CHECK (((char_length(subject) BETWEEN 1 AND 160) AND (subject !~ '[[:cntrl:]]'::text)))
);

CREATE TABLE public.media_chapters (
    chapter_id uuid DEFAULT gen_random_uuid() NOT NULL,
    version_id uuid NOT NULL,
    title text NOT NULL,
    start_ms bigint NOT NULL,
    end_ms bigint NOT NULL,
    CONSTRAINT media_chapters_check CHECK (((end_ms > start_ms) AND (end_ms <= '9007199254740991'::bigint))),
    CONSTRAINT media_chapters_start_ms_check CHECK ((start_ms >= 0))
);

CREATE TABLE public.media_contents (
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    snapshot_cache_key uuid,
    snapshot_installed boolean DEFAULT false,
    snapshot_recheck_required boolean DEFAULT false NOT NULL,
    CONSTRAINT media_contents_sha256_check CHECK ((octet_length(sha256) = 32)),
    CONSTRAINT media_contents_size_bytes_check CHECK ((size_bytes >= 0))
);

CREATE TABLE public.media_covers (
    cover_id uuid DEFAULT gen_random_uuid() NOT NULL,
    version_id uuid NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes integer NOT NULL,
    extension text NOT NULL,
    CONSTRAINT media_covers_extension_check CHECK ((extension = ANY (ARRAY['jpg'::text, 'png'::text]))),
    CONSTRAINT media_covers_sha256_check CHECK ((octet_length(sha256) = 32)),
    CONSTRAINT media_covers_size_bytes_check CHECK ((size_bytes > 0))
);

CREATE TABLE public.media_formats (
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    stream_index integer NOT NULL,
    container text NOT NULL,
    codec text NOT NULL,
    content_type text,
    CONSTRAINT media_formats_stream_index_check CHECK ((stream_index >= 0))
);

CREATE TABLE public.version_snapshot_faults (
    version_id uuid NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    observed_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    request_id uuid,
    error_code text NOT NULL,
    evidence text NOT NULL,
    CONSTRAINT version_snapshot_fault_evidence CHECK ((evidence = ANY (ARRAY['verified_installation'::text, 'invalid_snapshot'::text]))),
    CONSTRAINT version_snapshot_faults_error_code_check CHECK ((error_code = ANY (ARRAY['MEDIA_UNAVAILABLE'::text, 'MEDIA_GONE'::text])))
);

CREATE VIEW public.media_snapshot_access WITH (security_invoker='true') AS
 SELECT sha256,
    size_bytes,
    snapshot_cache_key,
    ((snapshot_installed IS DISTINCT FROM true) OR snapshot_recheck_required OR (EXISTS ( SELECT
           FROM public.version_snapshot_faults f
          WHERE ((f.sha256 = c.sha256) AND (f.size_bytes = c.size_bytes))))) AS snapshot_unavailable
   FROM public.media_contents c;

CREATE TABLE public.media_tracks (
    track_id uuid DEFAULT gen_random_uuid() NOT NULL,
    version_id uuid NOT NULL,
    ordinal integer NOT NULL,
    offset_ms bigint NOT NULL,
    duration_ms bigint NOT NULL,
    label text,
    stream_index integer NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    CONSTRAINT media_tracks_check CHECK (((duration_ms > 0) AND ((offset_ms + duration_ms) <= '9007199254740991'::bigint))),
    CONSTRAINT media_tracks_offset_ms_check CHECK ((offset_ms >= 0)),
    CONSTRAINT media_tracks_ordinal_check CHECK ((ordinal > 0)),
    CONSTRAINT media_tracks_stream_index_check CHECK ((stream_index >= 0))
);

CREATE TABLE public.media_versions (
    version_id uuid DEFAULT gen_random_uuid() NOT NULL,
    item_id uuid NOT NULL,
    signature bytea NOT NULL,
    duration_ms bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT media_versions_duration_ms_check CHECK (((duration_ms >= 1) AND (duration_ms <= '9007199254740991'::bigint))),
    CONSTRAINT media_versions_signature_check CHECK ((octet_length(signature) = 32))
);

CREATE VIEW public.media_version_snapshot_states WITH (security_invoker='true') AS
 SELECT v.version_id,
        CASE problems.severity
            WHEN 3 THEN 'faulted'::text
            WHEN 2 THEN 'uninstalled'::text
            WHEN 1 THEN 'unknown'::text
            ELSE 'installed'::text
        END AS state
   FROM (public.media_versions v
     LEFT JOIN ( SELECT t.version_id,
            max(issue.severity) AS severity
           FROM (( SELECT DISTINCT version_snapshot_faults.sha256,
                    version_snapshot_faults.size_bytes,
                    3 AS severity
                   FROM public.version_snapshot_faults
                UNION ALL
                 SELECT media_contents.sha256,
                    media_contents.size_bytes,
                        CASE
                            WHEN (media_contents.snapshot_installed IS FALSE) THEN 2
                            ELSE 1
                        END AS "case"
                   FROM public.media_contents
                  WHERE (media_contents.snapshot_installed IS NOT TRUE)) issue
             JOIN public.media_tracks t USING (sha256, size_bytes))
          GROUP BY t.version_id) problems USING (version_id));

CREATE TABLE public.membership_point_events (
    user_id uuid NOT NULL,
    kind text NOT NULL,
    idempotency_key uuid NOT NULL,
    actor uuid NOT NULL,
    delta bigint NOT NULL,
    balance_after bigint NOT NULL,
    reason text,
    days integer,
    max_points bigint,
    membership_expires_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    reward_date date,
    reward_step integer,
    reward_bonus integer,
    CONSTRAINT membership_point_event_shape CHECK (
CASE
    WHEN (kind = ANY (ARRAY['checkin'::text, 'listening'::text])) THEN ((actor = user_id) AND (reward_date IS NOT NULL) AND (reward_step IS NOT NULL) AND (reward_step >= 1) AND ((kind <> 'listening'::text) OR (reward_step <= 7)) AND (reward_bonus IS NOT NULL) AND ((reward_bonus >= 0) AND (reward_bonus <= 1000000)) AND (delta > reward_bonus) AND ((delta - reward_bonus) <= 1000000) AND (reason IS NOT NULL) AND (days IS NULL) AND (max_points IS NULL) AND (membership_expires_at IS NULL))
    ELSE ((reward_date IS NULL) AND (reward_step IS NULL) AND (reward_bonus IS NULL) AND
    CASE kind
        WHEN 'adjust'::text THEN ((delta <> 0) AND (reason IS NOT NULL) AND (days IS NULL) AND (max_points IS NULL) AND (membership_expires_at IS NULL))
        WHEN 'renew'::text THEN ((delta < 0) AND (reason IS NULL) AND (days IS NOT NULL) AND (max_points IS NOT NULL) AND ((- delta) <= max_points) AND (membership_expires_at IS NOT NULL))
        WHEN 'extend'::text THEN ((delta = 0) AND (reason IS NULL) AND (days IS NOT NULL) AND (max_points IS NULL) AND (membership_expires_at IS NOT NULL))
        ELSE false
    END)
END),
    CONSTRAINT membership_point_events_balance_after_check CHECK (((balance_after >= 0) AND (balance_after <= '9007199254740991'::bigint))),
    CONSTRAINT membership_point_events_days_check CHECK (((days >= 1) AND (days <= 3650))),
    CONSTRAINT membership_point_events_delta_check CHECK (((delta >= '-9007199254740991'::bigint) AND (delta <= '9007199254740991'::bigint))),
    CONSTRAINT membership_point_events_max_points_check CHECK (((max_points >= 1) AND (max_points <= '9007199254740991'::bigint))),
    CONSTRAINT membership_point_events_reason_check CHECK (((char_length(reason) BETWEEN 1 AND 200) AND (btrim(reason) <> ''::text)))
);

CREATE TABLE public.metrics_credentials (
    token_hash bytea NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    CONSTRAINT metrics_credentials_token_hash_check CHECK ((octet_length(token_hash) = 32))
);

CREATE TABLE public.named_entities (
    entity_id uuid DEFAULT gen_random_uuid() NOT NULL,
    kind text NOT NULL,
    name text NOT NULL,
    CONSTRAINT named_entities_kind_check CHECK ((kind = ANY (ARRAY['authors'::text, 'narrators'::text, 'series'::text]))),
    CONSTRAINT named_entities_name_check CHECK (((char_length(name) >= 1) AND (char_length(name) <= 256)))
);

CREATE TABLE public.notification_attempts (
    notification_id uuid NOT NULL,
    lease_id uuid NOT NULL,
    attempt integer NOT NULL,
    started_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    ended_at timestamp with time zone,
    result text,
    CONSTRAINT notification_attempts_attempt_check CHECK (((attempt >= 1) AND (attempt <= 4)))
);

CREATE TABLE public.notification_deliveries (
    notification_id uuid NOT NULL,
    state text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    due_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    lease_id uuid,
    lease_until timestamp with time zone,
    error_code text,
    CONSTRAINT notification_deliveries_attempts_check CHECK (((attempts >= 0) AND (attempts <= 4))),
    CONSTRAINT notification_deliveries_check CHECK (((state = 'sending'::text) = ((lease_id IS NOT NULL) AND (lease_until IS NOT NULL)))),
    CONSTRAINT notification_deliveries_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'sending'::text, 'delivered'::text, 'failed'::text, 'capacity'::text])))
);

CREATE TABLE public.operations_queue (
    singleton boolean DEFAULT true NOT NULL,
    paused boolean DEFAULT false NOT NULL,
    CONSTRAINT operations_queue_singleton_check CHECK (singleton)
);

CREATE TABLE public.playback_batches (
    user_id uuid NOT NULL,
    batch_id uuid NOT NULL,
    session_id uuid NOT NULL,
    request_sha256 bytea NOT NULL,
    response jsonb NOT NULL,
    CONSTRAINT playback_batches_request_sha256_check CHECK ((octet_length(request_sha256) = 32))
);

CREATE TABLE public.playback_branch_progress (
    session_id uuid NOT NULL,
    base_revision bigint NOT NULL,
    last_position jsonb NOT NULL,
    next_sequence bigint DEFAULT 1 NOT NULL,
    conflict_id uuid,
    branch_mode text DEFAULT 'progress'::text NOT NULL,
    CONSTRAINT playback_branch_progress_branch_mode_check CHECK ((branch_mode = ANY (ARRAY['progress'::text, 'history_only'::text])))
);

CREATE TABLE public.playback_conflicts (
    conflict_id uuid NOT NULL,
    user_id uuid NOT NULL,
    batch_id uuid NOT NULL,
    candidate jsonb NOT NULL,
    committed_at timestamp with time zone NOT NULL
);

CREATE TABLE public.playback_events (
    user_id uuid NOT NULL,
    event_id uuid NOT NULL,
    batch_id uuid NOT NULL,
    session_id uuid NOT NULL,
    item_id uuid NOT NULL,
    sequence bigint NOT NULL,
    request_sha256 bytea NOT NULL,
    listened_ms integer,
    entry jsonb,
    committed_at timestamp with time zone DEFAULT now() NOT NULL,
    "position" jsonb,
    hidden_from_history boolean DEFAULT false NOT NULL,
    CONSTRAINT playback_events_check CHECK (((listened_ms IS NULL) = (entry IS NULL))),
    CONSTRAINT playback_events_listened_ms_check CHECK (((listened_ms >= 1) AND (listened_ms <= 120000))),
    CONSTRAINT playback_events_request_sha256_check CHECK ((octet_length(request_sha256) = 32))
);

CREATE TABLE public.playback_sessions (
    session_id uuid NOT NULL,
    branch_id uuid NOT NULL,
    user_id uuid NOT NULL,
    device_id uuid NOT NULL,
    item_id uuid NOT NULL,
    version_id uuid NOT NULL,
    initial_base_revision bigint NOT NULL,
    start_position jsonb NOT NULL,
    active_until timestamp with time zone NOT NULL,
    sync_deadline_at timestamp with time zone NOT NULL,
    closed boolean DEFAULT false NOT NULL,
    target_id uuid,
    target_position jsonb,
    playback_mode text DEFAULT 'direct'::text NOT NULL,
    playback_hls boolean DEFAULT false NOT NULL,
    playback_mp4 boolean DEFAULT true NOT NULL,
    target_job_id uuid,
    CONSTRAINT derived_session_target CHECK (((target_job_id IS NULL) OR (target_id IS NOT NULL))),
    CONSTRAINT playback_sessions_check CHECK (((target_id IS NULL) = (target_position IS NULL))),
    CONSTRAINT playback_sessions_playback_mode_check CHECK ((playback_mode = ANY (ARRAY['direct'::text, 'remux'::text, 'transcode'::text])))
);

CREATE TABLE public.plugin_packages (
    id text NOT NULL,
    manifest jsonb NOT NULL,
    digest text NOT NULL,
    revision uuid NOT NULL,
    enabled boolean DEFAULT false NOT NULL,
    installed_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    updated_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    CONSTRAINT plugin_packages_check CHECK (((jsonb_typeof(manifest) = 'object'::text) AND (NOT ((manifest ->> 'id'::text) IS DISTINCT FROM id)) AND (NOT ((manifest -> 'schema_version'::text) IS DISTINCT FROM '1'::jsonb)) AND (octet_length((manifest)::text) <= 32768))),
    CONSTRAINT plugin_packages_digest_check CHECK (((digest COLLATE "C") ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT plugin_packages_id_check CHECK ((((id COLLATE "C") ~ '^[a-z][a-z0-9]*(-[a-z0-9]+)*$'::text) AND ((char_length(id) >= 3) AND (char_length(id) <= 64)) AND (id <> 'audiobookshelf'::text)))
);

CREATE TABLE public.reader_email (
    user_id uuid NOT NULL,
    email text,
    binding_id uuid,
    enabled boolean DEFAULT false NOT NULL,
    pending_email text,
    challenge_id uuid,
    challenge_hash bytea,
    challenge_expires_at timestamp with time zone,
    guesses integer DEFAULT 0 NOT NULL,
    resend_after timestamp with time zone DEFAULT '-infinity'::timestamp with time zone NOT NULL,
    welcome_until timestamp with time zone,
    CONSTRAINT reader_email_challenge_hash_check CHECK ((octet_length(challenge_hash) = 32)),
    CONSTRAINT reader_email_check CHECK (((email IS NULL) = (binding_id IS NULL))),
    CONSTRAINT reader_email_check1 CHECK (((pending_email IS NULL) = (challenge_id IS NULL))),
    CONSTRAINT reader_email_check2 CHECK (((pending_email IS NULL) = (challenge_hash IS NULL))),
    CONSTRAINT reader_email_check3 CHECK (((pending_email IS NULL) = (challenge_expires_at IS NULL))),
    CONSTRAINT reader_email_email_check CHECK (((octet_length(email) >= 1) AND (octet_length(email) <= 254))),
    CONSTRAINT reader_email_guesses_check CHECK (((guesses >= 0) AND (guesses <= 5))),
    CONSTRAINT reader_email_pending_email_check CHECK (((octet_length(pending_email) >= 1) AND (octet_length(pending_email) <= 254)))
);

CREATE TABLE public.reader_email_outbox (
    message_id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    kind text NOT NULL,
    event_key text NOT NULL,
    binding_id uuid NOT NULL,
    membership_expires_at timestamp with time zone,
    days integer,
    code text,
    due_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL,
    discard_at timestamp with time zone NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    lease_id uuid,
    finished_at timestamp with time zone,
    CONSTRAINT reader_email_outbox_attempts_check CHECK (((attempts >= 0) AND (attempts <= 6))),
    CONSTRAINT reader_email_outbox_check CHECK (((kind = 'renewed'::text) = (days IS NOT NULL))),
    CONSTRAINT reader_email_outbox_check1 CHECK (((kind = ANY (ARRAY['renewed'::text, 'expiring'::text, 'expired'::text, 'grace_ending'::text])) = (membership_expires_at IS NOT NULL))),
    CONSTRAINT reader_email_outbox_check2 CHECK ((((kind = 'verify'::text) AND (finished_at IS NULL)) = (code IS NOT NULL))),
    CONSTRAINT reader_email_outbox_check3 CHECK (((finished_at IS NULL) OR (lease_id IS NULL))),
    CONSTRAINT reader_email_outbox_code_check CHECK ((code ~ '^[0-9]{6}$'::text)),
    CONSTRAINT reader_email_outbox_days_check CHECK (((days >= 1) AND (days <= 3650))),
    CONSTRAINT reader_email_outbox_kind_check CHECK ((kind = ANY (ARRAY['verify'::text, 'welcome'::text, 'renewed'::text, 'expiring'::text, 'expired'::text, 'grace_ending'::text, 'feedback'::text])))
);

CREATE TABLE public.users (
    user_id uuid DEFAULT gen_random_uuid() NOT NULL,
    username text NOT NULL,
    password_hash text NOT NULL,
    is_operator boolean DEFAULT false NOT NULL,
    disabled_at timestamp with time zone,
    erased_at timestamp with time zone,
    closure_requested_at timestamp with time zone,
    closure_decided_at timestamp with time zone,
    preferences jsonb DEFAULT '{"theme": "system", "font_size": 100}'::jsonb NOT NULL,
    totp_key bytea,
    totp_step bigint DEFAULT '-1'::integer NOT NULL,
    membership_expires_at timestamp with time zone,
    points_balance bigint DEFAULT 0 NOT NULL,
    legacy_name_collision boolean DEFAULT false NOT NULL,
    CONSTRAINT users_password_hash_check CHECK ((password_hash ~~ '$argon2id$%'::text)),
    CONSTRAINT users_points_balance_check CHECK (((points_balance >= 0) AND (points_balance <= '9007199254740991'::bigint))),
    CONSTRAINT users_username_check CHECK (((char_length(username) >= 1) AND (char_length(username) <= 128)))
);

CREATE VIEW public.reader_email_sendable AS
 SELECT o.message_id,
    o.kind,
    u.username,
        CASE
            WHEN (o.kind = 'verify'::text) THEN e.pending_email
            ELSE e.email
        END AS recipient,
    o.membership_expires_at,
    o.days,
    o.code
   FROM ((public.reader_email_outbox o
     JOIN public.reader_email e USING (user_id))
     JOIN public.users u USING (user_id))
  WHERE ((o.finished_at IS NULL) AND (o.discard_at > statement_timestamp()) AND (NOT u.is_operator) AND (u.disabled_at IS NULL) AND (u.erased_at IS NULL) AND ((u.membership_expires_at IS NULL) OR ((u.membership_expires_at + '168:00:00'::interval) > statement_timestamp())) AND ((o.membership_expires_at IS NULL) OR (o.membership_expires_at = u.membership_expires_at)) AND
        CASE
            WHEN (o.kind = 'verify'::text) THEN ((o.binding_id = e.challenge_id) AND (e.guesses < 5) AND (e.challenge_expires_at > statement_timestamp()))
            ELSE (e.enabled AND (o.binding_id = e.binding_id))
        END);

CREATE TABLE public.registration_codes (
    address_key bytea NOT NULL,
    challenge_id uuid NOT NULL,
    code_hash bytea NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    resend_at timestamp with time zone NOT NULL,
    valid_until timestamp with time zone NOT NULL,
    CONSTRAINT registration_codes_address_key_check CHECK ((octet_length(address_key) = 32)),
    CONSTRAINT registration_codes_attempts_check CHECK (((attempts >= 0) AND (attempts <= 5))),
    CONSTRAINT registration_codes_code_hash_check CHECK ((octet_length(code_hash) = 32))
);

CREATE TABLE public.scan_attempts (
    job_id uuid NOT NULL,
    generation bigint NOT NULL,
    worker_id uuid,
    slot smallint,
    ready_at timestamp with time zone NOT NULL,
    started_at timestamp with time zone NOT NULL,
    heartbeat_at timestamp with time zone,
    lease_until timestamp with time zone,
    ended_at timestamp with time zone,
    outcome text,
    error_code text,
    recovery_reason text,
    reaped_at timestamp with time zone,
    reap_evidence text,
    counts jsonb,
    CONSTRAINT attempt_slot CHECK (((slot >= 1) AND (slot <= 96))),
    CONSTRAINT scan_attempts_check CHECK (((outcome IS NULL) = (ended_at IS NULL))),
    CONSTRAINT scan_attempts_check1 CHECK (((reaped_at IS NULL) = (reap_evidence IS NULL))),
    CONSTRAINT scan_attempts_generation_check CHECK ((generation > 0)),
    CONSTRAINT scan_attempts_outcome_check CHECK ((outcome = ANY (ARRAY['succeeded'::text, 'failed'::text, 'expired'::text, 'cancelled'::text]))),
    CONSTRAINT scan_attempts_reap_evidence_check CHECK ((reap_evidence = ANY (ARRAY['slot_released'::text, 'v8_operator_drain'::text])))
);

CREATE TABLE public.scan_file_cache (
    root_id uuid NOT NULL,
    fingerprint text NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    probe jsonb NOT NULL
);

CREATE TABLE public.scan_inventory_dirs (
    dir_id bigint NOT NULL,
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    parent_id bigint,
    name text NOT NULL COLLATE pg_catalog."C",
    path text NOT NULL,
    depth smallint NOT NULL,
    stamp text,
    cursor bigint DEFAULT 0 NOT NULL,
    entries integer DEFAULT 0 NOT NULL,
    done boolean DEFAULT false NOT NULL,
    epoch integer DEFAULT 1 NOT NULL,
    seen_epoch integer DEFAULT 0 NOT NULL,
    CONSTRAINT scan_inventory_dirs_depth_check CHECK (((depth >= 0) AND (depth <= 48))),
    CONSTRAINT scan_inventory_dirs_entries_check CHECK ((entries >= 0))
);

ALTER TABLE public.scan_inventory_dirs ALTER COLUMN dir_id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME public.scan_inventory_dirs_dir_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE public.scan_inventory_groups (
    group_id bigint NOT NULL,
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    group_path text NOT NULL,
    dir_id bigint NOT NULL,
    leaf_name text,
    path_hash bytea NOT NULL,
    staged boolean DEFAULT false NOT NULL,
    move_identity bytea,
    origin_id uuid,
    evidence jsonb,
    ordered_files jsonb
);

ALTER TABLE public.scan_inventory_groups ALTER COLUMN group_id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME public.scan_inventory_groups_group_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE public.scan_inventory_tracks (
    dir_id bigint NOT NULL,
    name text NOT NULL COLLATE pg_catalog."C"
);

CREATE TABLE public.scan_inventory_work (
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    entries integer DEFAULT 0 NOT NULL,
    slices integer DEFAULT 0 NOT NULL,
    CONSTRAINT scan_inventory_work_entries_check CHECK ((entries >= 0)),
    CONSTRAINT scan_inventory_work_slices_check CHECK ((slices >= 0))
);

CREATE TABLE public.scan_jobs (
    job_id uuid DEFAULT gen_random_uuid() NOT NULL,
    library_id uuid,
    mode text NOT NULL,
    state text DEFAULT 'queued'::text NOT NULL,
    processed bigint DEFAULT 0 NOT NULL,
    total bigint,
    generation bigint DEFAULT 0 NOT NULL,
    available_at timestamp with time zone DEFAULT now() NOT NULL,
    started_at timestamp with time zone,
    ended_at timestamp with time zone,
    error_code text,
    retry_of_job_id uuid,
    enumerated bigint DEFAULT 0 NOT NULL,
    cache_hits bigint DEFAULT 0 NOT NULL,
    probe_calls bigint DEFAULT 0 NOT NULL,
    catalog_writes bigint DEFAULT 0 NOT NULL,
    coverage jsonb DEFAULT '{}'::jsonb NOT NULL,
    kind text DEFAULT 'scan'::text NOT NULL,
    priority smallint DEFAULT 50 NOT NULL,
    max_attempts smallint DEFAULT 3 NOT NULL,
    submitted_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    worker_id uuid,
    slot smallint,
    lease_until timestamp with time zone,
    heartbeat_at timestamp with time zone,
    result jsonb,
    version_id uuid,
    generation_spec jsonb,
    result_artifact_ids uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    parameters_sha256 bytea NOT NULL,
    target_item_id uuid,
    target_version_id uuid,
    target_root_id uuid,
    automatic boolean DEFAULT false NOT NULL,
    quiet boolean DEFAULT false NOT NULL,
    requested_by uuid,
    CONSTRAINT job_kind_parameters CHECK ((((kind = 'scan'::text) AND (mode = ANY (ARRAY['full'::text, 'incremental'::text])) AND (library_id IS NOT NULL) AND (version_id IS NULL) AND (generation_spec IS NULL)) OR ((kind = ANY (ARRAY['prebuild'::text, 'on_demand'::text])) AND (mode = ANY (ARRAY['mp4'::text, 'hls'::text])) AND (library_id IS NOT NULL) AND (version_id IS NOT NULL) AND (generation_spec IS NOT NULL) AND (jsonb_typeof(generation_spec) = 'object'::text)) OR ((kind = 'cleanup'::text) AND (mode = ANY (ARRAY['derived_cache'::text, 'orphan_attempts'::text])) AND (library_id IS NULL) AND (version_id IS NULL) AND (generation_spec IS NULL)) OR ((kind = 'catalog_batch'::text) AND (mode = 'tags'::text) AND (library_id IS NOT NULL) AND (version_id IS NULL) AND (generation_spec IS NOT NULL) AND (jsonb_typeof(generation_spec) = 'object'::text)))),
    CONSTRAINT job_lane_slot CHECK (((slot IS NULL) OR ((kind = ANY (ARRAY['scan'::text, 'catalog_batch'::text])) AND ((slot >= 1) AND (slot <= 32))) OR ((kind = 'on_demand'::text) AND ((slot >= 33) AND (slot <= 64))) OR ((kind = ANY (ARRAY['prebuild'::text, 'cleanup'::text])) AND ((slot >= 65) AND (slot <= 96))))),
    CONSTRAINT scan_jobs_check CHECK ((total >= processed)),
    CONSTRAINT scan_jobs_check1 CHECK (((target_item_id IS NULL) OR (kind = 'scan'::text))),
    CONSTRAINT scan_jobs_check2 CHECK (((target_version_id IS NULL) OR (target_item_id IS NOT NULL))),
    CONSTRAINT scan_jobs_check3 CHECK (((NOT automatic) OR (kind = 'scan'::text))),
    CONSTRAINT scan_jobs_check4 CHECK (((NOT quiet) OR (automatic AND (state = 'succeeded'::text) AND (catalog_writes = 0) AND (generation = 1) AND (error_code IS NULL)))),
    CONSTRAINT scan_jobs_check5 CHECK (((target_root_id IS NULL) OR ((kind = 'scan'::text) AND (target_item_id IS NULL)))),
    CONSTRAINT scan_jobs_execution CHECK ((((state = ANY (ARRAY['running'::text, 'cancel_requested'::text])) AND (worker_id IS NOT NULL) AND (slot IS NOT NULL) AND (lease_until IS NOT NULL) AND (heartbeat_at IS NOT NULL)) OR ((state <> ALL (ARRAY['running'::text, 'cancel_requested'::text])) AND (worker_id IS NULL) AND (slot IS NULL) AND (lease_until IS NULL) AND (heartbeat_at IS NULL)))),
    CONSTRAINT scan_jobs_generation_check CHECK ((generation >= 0)),
    CONSTRAINT scan_jobs_max_attempts_check CHECK (((max_attempts >= 1) AND (max_attempts <= 10))),
    CONSTRAINT scan_jobs_priority_check CHECK (((priority >= 0) AND (priority <= 100))),
    CONSTRAINT scan_jobs_processed_check CHECK ((processed >= 0)),
    CONSTRAINT scan_jobs_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'running'::text, 'retry_wait'::text, 'succeeded'::text, 'failed'::text, 'cancel_requested'::text, 'cancelled'::text])))
);

CREATE TABLE public.scan_limits (
    singleton boolean DEFAULT true NOT NULL,
    active_slots smallint DEFAULT 2 NOT NULL,
    storage_id uuid,
    delayed_retries integer DEFAULT 64 NOT NULL,
    CONSTRAINT scan_limits_active_slots_check CHECK (((active_slots >= 1) AND (active_slots <= 32))),
    CONSTRAINT scan_limits_delayed_retries_check CHECK (((delayed_retries >= 0) AND (delayed_retries <= 1000))),
    CONSTRAINT scan_limits_singleton_check CHECK (singleton)
);

CREATE TABLE public.scan_location_history (
    history_id uuid DEFAULT gen_random_uuid() NOT NULL,
    location_id uuid NOT NULL,
    generation bigint NOT NULL,
    relative_path text NOT NULL,
    version_id uuid,
    files jsonb NOT NULL,
    state text NOT NULL,
    recorded_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT scan_location_history_generation_check CHECK ((generation > 0))
);

CREATE TABLE public.scan_locations (
    location_id uuid DEFAULT gen_random_uuid() NOT NULL,
    library_id uuid NOT NULL,
    root_id uuid NOT NULL,
    relative_path text NOT NULL,
    item_id uuid NOT NULL,
    version_id uuid,
    move_identity bytea,
    files jsonb NOT NULL,
    state text NOT NULL,
    diagnostic text,
    path_claimed boolean DEFAULT true NOT NULL,
    source_file_keys jsonb,
    CONSTRAINT scan_locations_files_check CHECK ((jsonb_typeof(files) = 'array'::text)),
    CONSTRAINT scan_locations_source_file_keys_check CHECK (((jsonb_typeof(source_file_keys) = 'array'::text) AND (source_file_keys <> '[]'::jsonb))),
    CONSTRAINT scan_locations_state_check CHECK ((state = ANY (ARRAY['available'::text, 'missing'::text, 'pending'::text, 'invalid'::text]))),
    CONSTRAINT scan_locations_unclaimed_missing CHECK ((path_claimed OR (state = 'missing'::text)))
);

CREATE TABLE public.scan_object_claims (
    kind text NOT NULL,
    sha256 bytea NOT NULL,
    size_bytes bigint NOT NULL,
    job_id uuid NOT NULL,
    generation bigint NOT NULL,
    CONSTRAINT scan_object_claims_kind_check CHECK ((kind = ANY (ARRAY['track'::text, 'jpg'::text, 'png'::text]))),
    CONSTRAINT scan_object_claims_sha256_check CHECK ((octet_length(sha256) = 32)),
    CONSTRAINT scan_object_claims_size_bytes_check CHECK ((size_bytes > 0))
);

CREATE TABLE public.scan_run_files (
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    execution_generation bigint NOT NULL,
    path text NOT NULL,
    path_hash bytea NOT NULL,
    state text NOT NULL,
    code text NOT NULL
);

CREATE TABLE public.scan_runs (
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    generation bigint NOT NULL,
    state text NOT NULL,
    file_diagnostics jsonb DEFAULT '{}'::jsonb NOT NULL,
    execution_generation bigint NOT NULL,
    walked_entries integer DEFAULT 0 NOT NULL,
    inventory_slices integer DEFAULT 0 NOT NULL,
    reused_entries integer DEFAULT 0 NOT NULL,
    enumeration_buffer_peak integer DEFAULT 0 NOT NULL,
    CONSTRAINT scan_runs_enumeration_buffer_peak_check CHECK ((enumeration_buffer_peak >= 0)),
    CONSTRAINT scan_runs_file_diagnostics_check CHECK ((jsonb_typeof(file_diagnostics) = 'object'::text)),
    CONSTRAINT scan_runs_generation_check CHECK ((generation > 0)),
    CONSTRAINT scan_runs_inventory_slices_check CHECK ((inventory_slices >= 0)),
    CONSTRAINT scan_runs_reused_entries_check CHECK ((reused_entries >= 0)),
    CONSTRAINT scan_runs_state_check CHECK ((state = ANY (ARRAY['enumerating'::text, 'complete'::text, 'offline'::text, 'interrupted'::text]))),
    CONSTRAINT scan_runs_walked_entries_check CHECK ((walked_entries >= 0))
);

CREATE TABLE public.scan_workers (
    worker_id uuid NOT NULL,
    claiming_until timestamp with time zone NOT NULL
);

CREATE TABLE public.site_rules (
    singleton boolean DEFAULT true NOT NULL,
    version bigint DEFAULT 1 NOT NULL,
    name text DEFAULT '有声书库'::text NOT NULL,
    announcement text DEFAULT ''::text NOT NULL,
    help text DEFAULT ''::text NOT NULL,
    contact text DEFAULT ''::text NOT NULL,
    registration text DEFAULT 'invite'::text NOT NULL,
    maintenance boolean DEFAULT false NOT NULL,
    points_enabled boolean DEFAULT false NOT NULL,
    points_per_day integer DEFAULT 1 NOT NULL,
    default_group_id uuid NOT NULL,
    scanner_parse_subtitle boolean DEFAULT false NOT NULL,
    checkin_points integer DEFAULT 0 NOT NULL,
    streak_bonus integer DEFAULT 0 NOT NULL,
    listen_minutes integer DEFAULT 30 NOT NULL,
    listen_points integer DEFAULT 0 NOT NULL,
    weekly_bonus integer DEFAULT 0 NOT NULL,
    week_discount integer DEFAULT 0 NOT NULL,
    month_discount integer DEFAULT 0 NOT NULL,
    year_discount integer DEFAULT 0 NOT NULL,
    CONSTRAINT site_rules_announcement_check CHECK ((char_length(announcement) <= 500)),
    CONSTRAINT site_rules_check CHECK (((checkin_points > 0) OR (streak_bonus = 0))),
    CONSTRAINT site_rules_check1 CHECK (((listen_points > 0) OR (weekly_bonus = 0))),
    CONSTRAINT site_rules_checkin_points_check CHECK (((checkin_points >= 0) AND (checkin_points <= 1000000))),
    CONSTRAINT site_rules_contact_check CHECK ((char_length(contact) <= 200)),
    CONSTRAINT site_rules_help_check CHECK ((char_length(help) <= 300)),
    CONSTRAINT site_rules_listen_minutes_check CHECK (((listen_minutes >= 1) AND (listen_minutes <= 1440))),
    CONSTRAINT site_rules_listen_points_check CHECK (((listen_points >= 0) AND (listen_points <= 1000000))),
    CONSTRAINT site_rules_month_discount_check CHECK (((month_discount >= 0) AND (month_discount <= 90))),
    CONSTRAINT site_rules_name_check CHECK (((char_length(name) >= 1) AND (char_length(name) <= 100))),
    CONSTRAINT site_rules_points_per_day_check CHECK ((points_per_day > 0)),
    CONSTRAINT site_rules_registration_check CHECK ((registration = ANY (ARRAY['closed'::text, 'invite'::text, 'open'::text]))),
    CONSTRAINT site_rules_singleton_check CHECK (singleton),
    CONSTRAINT site_rules_streak_bonus_check CHECK (((streak_bonus >= 0) AND (streak_bonus <= 1000000))),
    CONSTRAINT site_rules_version_check CHECK ((version > 0)),
    CONSTRAINT site_rules_week_discount_check CHECK (((week_discount >= 0) AND (week_discount <= 90))),
    CONSTRAINT site_rules_weekly_bonus_check CHECK (((weekly_bonus >= 0) AND (weekly_bonus <= 1000000))),
    CONSTRAINT site_rules_year_discount_check CHECK (((year_discount >= 0) AND (year_discount <= 90)))
);

CREATE TABLE public.smtp_settings (
    singleton boolean DEFAULT true NOT NULL,
    enabled boolean DEFAULT false NOT NULL,
    from_address text DEFAULT ''::text NOT NULL,
    host text DEFAULT ''::text NOT NULL,
    port integer DEFAULT 465 NOT NULL,
    security text DEFAULT 'tls'::text NOT NULL,
    auth boolean DEFAULT true NOT NULL,
    username text DEFAULT ''::text NOT NULL,
    password_ciphertext bytea,
    test_after timestamp with time zone DEFAULT '-infinity'::timestamp with time zone NOT NULL,
    registration_email_required boolean DEFAULT false NOT NULL,
    email_filter jsonb DEFAULT '{"mode": "allowlist", "enabled": false, "keywords": ""}'::jsonb NOT NULL,
    CONSTRAINT smtp_settings_check CHECK (((NOT enabled) OR ((from_address <> ''::text) AND (host <> ''::text) AND ((NOT auth) OR (password_ciphertext IS NOT NULL))))),
    CONSTRAINT smtp_settings_check1 CHECK (((NOT registration_email_required) OR enabled)),
    CONSTRAINT smtp_settings_email_filter_check CHECK (((jsonb_typeof(email_filter) = 'object'::text) AND (email_filter ?& ARRAY['enabled'::text, 'mode'::text, 'keywords'::text]) AND (jsonb_typeof((email_filter -> 'enabled'::text)) = 'boolean'::text) AND ((email_filter ->> 'mode'::text) = ANY (ARRAY['allowlist'::text, 'blocklist'::text])) AND (jsonb_typeof((email_filter -> 'keywords'::text)) = 'string'::text) AND (length((email_filter ->> 'keywords'::text)) <= 4000) AND (((email_filter ->> 'enabled'::text) = 'false'::text) OR ((email_filter ->> 'keywords'::text) <> ''::text)))),
    CONSTRAINT smtp_settings_from_address_check CHECK ((octet_length(from_address) <= 254)),
    CONSTRAINT smtp_settings_host_check CHECK ((octet_length(host) <= 253)),
    CONSTRAINT smtp_settings_password_ciphertext_check CHECK (((octet_length(password_ciphertext) >= 29) AND (octet_length(password_ciphertext) <= 1052))),
    CONSTRAINT smtp_settings_port_check CHECK (((port >= 1) AND (port <= 65535))),
    CONSTRAINT smtp_settings_security_check CHECK ((security = ANY (ARRAY['tls'::text, 'starttls'::text]))),
    CONSTRAINT smtp_settings_singleton_check CHECK (singleton),
    CONSTRAINT smtp_settings_username_check CHECK ((octet_length(username) <= 512))
);

CREATE TABLE public.user_bookmarks (
    bookmark_id uuid NOT NULL,
    user_id uuid NOT NULL,
    item_id uuid NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    "position" jsonb NOT NULL,
    note text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT user_bookmarks_note_check CHECK ((char_length(note) <= 2048)),
    CONSTRAINT user_bookmarks_revision_check CHECK (((revision >= 1) AND (revision <= '9007199254740991'::bigint)))
);

CREATE TABLE public.user_collections (
    user_id uuid NOT NULL,
    collection_id uuid NOT NULL,
    name text,
    item_ids uuid[] NOT NULL,
    revision bigint NOT NULL,
    CONSTRAINT user_collections_check CHECK (((collection_id = '00000000-0000-0000-0000-000000000000'::uuid) = (name IS NULL))),
    CONSTRAINT user_collections_item_ids_check CHECK ((cardinality(item_ids) <= 100)),
    CONSTRAINT user_collections_name_check CHECK (((char_length(btrim(name)) >= 1) AND (char_length(btrim(name)) <= 100))),
    CONSTRAINT user_collections_revision_check CHECK (((revision >= 1) AND (revision <= '9007199254740991'::bigint)))
);

CREATE TABLE public.user_completion (
    user_id uuid NOT NULL,
    item_id uuid NOT NULL,
    revision bigint DEFAULT 0 NOT NULL,
    completed boolean DEFAULT false NOT NULL,
    hidden_revision bigint,
    CONSTRAINT user_completion_revision_check CHECK (((revision >= 0) AND (revision <= '9007199254740991'::bigint)))
);

CREATE TABLE public.user_presence (
    user_id uuid NOT NULL,
    device_id uuid NOT NULL,
    seen_at timestamp with time zone DEFAULT statement_timestamp() NOT NULL
);

CREATE TABLE public.user_progress (
    user_id uuid NOT NULL,
    item_id uuid NOT NULL,
    revision bigint DEFAULT 0 NOT NULL,
    "position" jsonb,
    last_confirmed_at timestamp with time zone,
    hidden_revision bigint,
    CONSTRAINT user_progress_revision_check CHECK (((revision >= 0) AND (revision <= '9007199254740991'::bigint)))
);

CREATE TABLE public.user_shelf (
    user_id uuid NOT NULL,
    item_id uuid NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL
);

ALTER TABLE ONLY public.abs_import_batches
    ADD CONSTRAINT abs_import_batches_pkey PRIMARY KEY (batch_id);

ALTER TABLE ONLY public.abs_import_items
    ADD CONSTRAINT abs_import_items_item_id_key UNIQUE (item_id);

ALTER TABLE ONLY public.abs_import_items
    ADD CONSTRAINT abs_import_items_pkey PRIMARY KEY (source_instance, source_item);

ALTER TABLE ONLY public.abs_import_libraries
    ADD CONSTRAINT abs_import_libraries_pkey PRIMARY KEY (source_instance, source_library);

ALTER TABLE ONLY public.abs_import_listening
    ADD CONSTRAINT abs_import_listening_pkey PRIMARY KEY (source_instance, source_user, source_item, kind, source_key);

ALTER TABLE ONLY public.abs_import_locations
    ADD CONSTRAINT abs_import_locations_pkey PRIMARY KEY (source_instance, source_item, batch_id);

ALTER TABLE ONLY public.abs_import_pending_tracks
    ADD CONSTRAINT abs_import_pending_tracks_pkey PRIMARY KEY (sha256, size_bytes);

ALTER TABLE ONLY public.abs_import_results
    ADD CONSTRAINT abs_import_results_pkey PRIMARY KEY (batch_id, source_item);

ALTER TABLE ONLY public.abs_import_users
    ADD CONSTRAINT abs_import_users_pkey PRIMARY KEY (source_instance, source_user);

ALTER TABLE ONLY public.abs_import_users
    ADD CONSTRAINT abs_import_users_source_instance_target_user_key UNIQUE (source_instance, target_user);

ALTER TABLE ONLY public.abs_import_versions
    ADD CONSTRAINT abs_import_versions_pkey PRIMARY KEY (source_instance, source_item, source_version);

ALTER TABLE ONLY public.access_group_limits
    ADD CONSTRAINT access_group_limits_pkey PRIMARY KEY (group_id);

ALTER TABLE ONLY public.access_group_members
    ADD CONSTRAINT access_group_members_pkey PRIMARY KEY (group_id, user_id);

ALTER TABLE ONLY public.access_group_rights
    ADD CONSTRAINT access_group_rights_pkey PRIMARY KEY (group_id, library_id);

ALTER TABLE ONLY public.access_groups
    ADD CONSTRAINT access_groups_pkey PRIMARY KEY (group_id);

ALTER TABLE ONLY public.account_avatars
    ADD CONSTRAINT account_avatars_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.account_events
    ADD CONSTRAINT account_events_pkey PRIMARY KEY (event_id);

ALTER TABLE ONLY public.account_export_chunks
    ADD CONSTRAINT account_export_chunks_pkey PRIMARY KEY (export_id, chunk_index);

ALTER TABLE ONLY public.account_exports
    ADD CONSTRAINT account_exports_export_id_key UNIQUE (export_id);

ALTER TABLE ONLY public.account_exports
    ADD CONSTRAINT account_exports_pkey PRIMARY KEY (user_id, export_id);

ALTER TABLE ONLY public.account_exports
    ADD CONSTRAINT account_exports_user_id_previous_id_key UNIQUE NULLS NOT DISTINCT (user_id, previous_id);

ALTER TABLE ONLY public.account_tokens
    ADD CONSTRAINT account_tokens_pkey PRIMARY KEY (token_hash);

ALTER TABLE ONLY public.administrator_initialization
    ADD CONSTRAINT administrator_initialization_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.archived_playback_receipts
    ADD CONSTRAINT archived_playback_receipts_pkey PRIMARY KEY (user_id, batch_id);

ALTER TABLE ONLY public.audit_policy
    ADD CONSTRAINT audit_policy_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.auth_budgets
    ADD CONSTRAINT auth_budgets_pkey PRIMARY KEY (lane, bucket);

ALTER TABLE ONLY public.builtin_plugins
    ADD CONSTRAINT builtin_plugins_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.catalog_batch_previews
    ADD CONSTRAINT catalog_batch_previews_job_id_key UNIQUE (job_id);

ALTER TABLE ONLY public.catalog_batch_previews
    ADD CONSTRAINT catalog_batch_previews_pkey PRIMARY KEY (preview_id);

ALTER TABLE ONLY public.catalog_batch_results
    ADD CONSTRAINT catalog_batch_results_pkey PRIMARY KEY (job_id, item_id);

ALTER TABLE ONLY public.catalog_items
    ADD CONSTRAINT catalog_items_library_id_item_id_key UNIQUE (library_id, item_id);

ALTER TABLE ONLY public.catalog_items
    ADD CONSTRAINT catalog_items_pkey PRIMARY KEY (item_id);

ALTER TABLE ONLY public.catalog_receipts
    ADD CONSTRAINT catalog_receipts_pkey PRIMARY KEY (user_id, device_id, operation, target, key);

ALTER TABLE ONLY public.credential_families
    ADD CONSTRAINT credential_families_pkey PRIMARY KEY (family_id);

ALTER TABLE ONLY public.credentials
    ADD CONSTRAINT credentials_pkey PRIMARY KEY (access_hash);

ALTER TABLE ONLY public.credentials
    ADD CONSTRAINT credentials_refresh_hash_key UNIQUE (refresh_hash);

ALTER TABLE ONLY public.derived_files
    ADD CONSTRAINT derived_files_pkey PRIMARY KEY (file_id);

ALTER TABLE ONLY public.derived_outputs
    ADD CONSTRAINT derived_outputs_pkey PRIMARY KEY (job_id);

ALTER TABLE ONLY public.derived_staging
    ADD CONSTRAINT derived_staging_pkey PRIMARY KEY (job_id, generation);

ALTER TABLE ONLY public.derived_usage
    ADD CONSTRAINT derived_usage_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.devices
    ADD CONSTRAINT devices_pkey PRIMARY KEY (device_id);

ALTER TABLE ONLY public.download_leases
    ADD CONSTRAINT download_leases_pkey PRIMARY KEY (user_id, device_id, version_id);

ALTER TABLE ONLY public.download_transfers
    ADD CONSTRAINT download_transfers_pkey PRIMARY KEY (request_id);

ALTER TABLE ONLY public.feedback_notifications
    ADD CONSTRAINT feedback_notifications_feedback_id_feedback_revision_key UNIQUE (feedback_id, feedback_revision);

ALTER TABLE ONLY public.feedback_notifications
    ADD CONSTRAINT feedback_notifications_pkey PRIMARY KEY (notification_id);

ALTER TABLE ONLY public.feedback
    ADD CONSTRAINT feedback_pkey PRIMARY KEY (feedback_id);

ALTER TABLE ONLY public.geetest_receipts
    ADD CONSTRAINT geetest_receipts_pkey PRIMARY KEY (digest);

ALTER TABLE ONLY public.geetest_settings
    ADD CONSTRAINT geetest_settings_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.hidden_job_records
    ADD CONSTRAINT hidden_job_records_pkey PRIMARY KEY (user_id, job_id);

ALTER TABLE ONLY public.individual_grants
    ADD CONSTRAINT individual_grants_pkey PRIMARY KEY (user_id, library_id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_batch_id_position_key UNIQUE (batch_id, "position");

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_pkey PRIMARY KEY (invite_id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_token_hash_key UNIQUE (token_hash);

ALTER TABLE ONLY public.invite_batches
    ADD CONSTRAINT invite_batches_pkey PRIMARY KEY (batch_id);

ALTER TABLE ONLY public.item_entities
    ADD CONSTRAINT item_entities_pkey PRIMARY KEY (item_id, entity_id);

ALTER TABLE ONLY public.legacy_snapshot_fault_history
    ADD CONSTRAINT legacy_snapshot_fault_history_pkey PRIMARY KEY (version_id, sha256, size_bytes);

ALTER TABLE ONLY public.libraries
    ADD CONSTRAINT libraries_pkey PRIMARY KEY (library_id);

ALTER TABLE ONLY public.library_downloaders
    ADD CONSTRAINT library_downloaders_pkey PRIMARY KEY (user_id, library_id);

ALTER TABLE ONLY public.library_grants
    ADD CONSTRAINT library_grants_pkey PRIMARY KEY (user_id, library_id);

ALTER TABLE ONLY public.library_roots
    ADD CONSTRAINT library_roots_library_id_root_id_key UNIQUE (library_id, root_id);

ALTER TABLE ONLY public.library_roots
    ADD CONSTRAINT library_roots_pkey PRIMARY KEY (root_id);

ALTER TABLE ONLY public.mail_templates
    ADD CONSTRAINT mail_templates_pkey PRIMARY KEY (kind);

ALTER TABLE ONLY public.media_chapters
    ADD CONSTRAINT media_chapters_pkey PRIMARY KEY (chapter_id);

ALTER TABLE ONLY public.media_contents
    ADD CONSTRAINT media_contents_pkey PRIMARY KEY (sha256, size_bytes);

ALTER TABLE ONLY public.media_covers
    ADD CONSTRAINT media_covers_pkey PRIMARY KEY (cover_id);

ALTER TABLE ONLY public.media_covers
    ADD CONSTRAINT media_covers_version_id_cover_id_key UNIQUE (version_id, cover_id);

ALTER TABLE ONLY public.media_covers
    ADD CONSTRAINT media_covers_version_id_sha256_size_bytes_key UNIQUE (version_id, sha256, size_bytes);

ALTER TABLE ONLY public.media_formats
    ADD CONSTRAINT media_formats_pkey PRIMARY KEY (sha256, size_bytes, stream_index);

ALTER TABLE ONLY public.media_tracks
    ADD CONSTRAINT media_tracks_pkey PRIMARY KEY (track_id);

ALTER TABLE ONLY public.media_tracks
    ADD CONSTRAINT media_tracks_version_id_ordinal_key UNIQUE (version_id, ordinal);

ALTER TABLE ONLY public.media_versions
    ADD CONSTRAINT media_versions_item_id_signature_key UNIQUE (item_id, signature);

ALTER TABLE ONLY public.media_versions
    ADD CONSTRAINT media_versions_item_id_version_id_key UNIQUE (item_id, version_id);

ALTER TABLE ONLY public.media_versions
    ADD CONSTRAINT media_versions_pkey PRIMARY KEY (version_id);

ALTER TABLE ONLY public.membership_point_events
    ADD CONSTRAINT membership_point_events_pkey PRIMARY KEY (user_id, kind, idempotency_key);

ALTER TABLE ONLY public.metrics_credentials
    ADD CONSTRAINT metrics_credentials_pkey PRIMARY KEY (token_hash);

ALTER TABLE ONLY public.named_entities
    ADD CONSTRAINT named_entities_kind_name_key UNIQUE (kind, name);

ALTER TABLE ONLY public.named_entities
    ADD CONSTRAINT named_entities_pkey PRIMARY KEY (entity_id);

ALTER TABLE ONLY public.notification_attempts
    ADD CONSTRAINT notification_attempts_pkey PRIMARY KEY (notification_id, lease_id);

ALTER TABLE ONLY public.notification_deliveries
    ADD CONSTRAINT notification_deliveries_pkey PRIMARY KEY (notification_id);

ALTER TABLE ONLY public.operations_queue
    ADD CONSTRAINT operations_queue_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.playback_batches
    ADD CONSTRAINT playback_batches_pkey PRIMARY KEY (user_id, batch_id);

ALTER TABLE ONLY public.playback_branch_progress
    ADD CONSTRAINT playback_branch_progress_pkey PRIMARY KEY (session_id);

ALTER TABLE ONLY public.playback_conflicts
    ADD CONSTRAINT playback_conflicts_pkey PRIMARY KEY (conflict_id);

ALTER TABLE ONLY public.playback_conflicts
    ADD CONSTRAINT playback_conflicts_user_id_batch_id_key UNIQUE (user_id, batch_id);

ALTER TABLE ONLY public.playback_events
    ADD CONSTRAINT playback_events_pkey PRIMARY KEY (user_id, event_id);

ALTER TABLE ONLY public.playback_events
    ADD CONSTRAINT playback_events_session_id_sequence_key UNIQUE (session_id, sequence);

ALTER TABLE ONLY public.playback_sessions
    ADD CONSTRAINT playback_sessions_branch_id_key UNIQUE (branch_id);

ALTER TABLE ONLY public.playback_sessions
    ADD CONSTRAINT playback_sessions_pkey PRIMARY KEY (session_id);

ALTER TABLE ONLY public.plugin_packages
    ADD CONSTRAINT plugin_packages_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.reader_email_outbox
    ADD CONSTRAINT reader_email_outbox_pkey PRIMARY KEY (message_id);

ALTER TABLE ONLY public.reader_email_outbox
    ADD CONSTRAINT reader_email_outbox_user_id_kind_event_key_key UNIQUE (user_id, kind, event_key);

ALTER TABLE ONLY public.reader_email
    ADD CONSTRAINT reader_email_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.registration_codes
    ADD CONSTRAINT registration_codes_pkey PRIMARY KEY (address_key);

ALTER TABLE ONLY public.scan_attempts
    ADD CONSTRAINT scan_attempts_pkey PRIMARY KEY (job_id, generation);

ALTER TABLE ONLY public.scan_file_cache
    ADD CONSTRAINT scan_file_cache_pkey PRIMARY KEY (root_id, fingerprint);

ALTER TABLE ONLY public.scan_inventory_dirs
    ADD CONSTRAINT scan_inventory_dirs_parent_id_name_key UNIQUE (parent_id, name);

ALTER TABLE ONLY public.scan_inventory_dirs
    ADD CONSTRAINT scan_inventory_dirs_pkey PRIMARY KEY (dir_id);

ALTER TABLE ONLY public.scan_inventory_groups
    ADD CONSTRAINT scan_inventory_groups_job_id_root_id_path_hash_key UNIQUE (job_id, root_id, path_hash);

ALTER TABLE ONLY public.scan_inventory_groups
    ADD CONSTRAINT scan_inventory_groups_pkey PRIMARY KEY (group_id);

ALTER TABLE ONLY public.scan_inventory_tracks
    ADD CONSTRAINT scan_inventory_tracks_pkey PRIMARY KEY (dir_id, name);

ALTER TABLE ONLY public.scan_inventory_work
    ADD CONSTRAINT scan_inventory_work_pkey PRIMARY KEY (job_id, root_id);

ALTER TABLE ONLY public.scan_jobs
    ADD CONSTRAINT scan_jobs_pkey PRIMARY KEY (job_id);

ALTER TABLE ONLY public.scan_limits
    ADD CONSTRAINT scan_limits_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.scan_location_history
    ADD CONSTRAINT scan_location_history_pkey PRIMARY KEY (history_id);

ALTER TABLE ONLY public.scan_locations
    ADD CONSTRAINT scan_locations_item_id_key UNIQUE (item_id);

ALTER TABLE ONLY public.scan_locations
    ADD CONSTRAINT scan_locations_pkey PRIMARY KEY (location_id);

ALTER TABLE ONLY public.scan_object_claims
    ADD CONSTRAINT scan_object_claims_pkey PRIMARY KEY (kind, sha256, size_bytes, job_id, generation);

ALTER TABLE ONLY public.scan_run_files
    ADD CONSTRAINT scan_run_files_pkey PRIMARY KEY (job_id, root_id, execution_generation, path_hash);

ALTER TABLE ONLY public.scan_runs
    ADD CONSTRAINT scan_runs_pkey PRIMARY KEY (job_id, execution_generation, root_id);

ALTER TABLE ONLY public.scan_runs
    ADD CONSTRAINT scan_runs_root_id_generation_key UNIQUE (root_id, generation);

ALTER TABLE ONLY public.scan_workers
    ADD CONSTRAINT scan_workers_pkey PRIMARY KEY (worker_id);

ALTER TABLE ONLY public.site_rules
    ADD CONSTRAINT site_rules_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.smtp_settings
    ADD CONSTRAINT smtp_settings_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY public.user_bookmarks
    ADD CONSTRAINT user_bookmarks_pkey PRIMARY KEY (bookmark_id);

ALTER TABLE ONLY public.user_collections
    ADD CONSTRAINT user_collections_pkey PRIMARY KEY (user_id, collection_id);

ALTER TABLE ONLY public.user_completion
    ADD CONSTRAINT user_completion_pkey PRIMARY KEY (user_id, item_id);

ALTER TABLE ONLY public.user_presence
    ADD CONSTRAINT user_presence_pkey PRIMARY KEY (user_id, device_id);

ALTER TABLE ONLY public.user_progress
    ADD CONSTRAINT user_progress_pkey PRIMARY KEY (user_id, item_id);

ALTER TABLE ONLY public.user_shelf
    ADD CONSTRAINT user_shelf_pkey PRIMARY KEY (user_id, item_id);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_username_key UNIQUE (username);

ALTER TABLE ONLY public.version_snapshot_faults
    ADD CONSTRAINT version_snapshot_faults_pkey PRIMARY KEY (version_id, sha256, size_bytes);

CREATE INDEX abs_import_bookmark_receipt ON public.abs_import_listening USING btree (target_bookmark) WHERE (target_bookmark IS NOT NULL);

CREATE UNIQUE INDEX access_group_names ON public.access_groups USING btree (lower(name)) WHERE (retired_at IS NULL);

CREATE INDEX access_memberships ON public.access_group_members USING btree (user_id, group_id);

CREATE INDEX account_events_action_page ON public.account_events USING btree (action, event_id DESC);

CREATE INDEX account_events_by_invite ON public.account_events USING btree (((details ->> 'invite_id'::text)), event_id DESC) WHERE ((action = 'account_joined'::text) AND ((details ->> 'invite_id'::text) IS NOT NULL));

CREATE INDEX account_events_expiry ON public.account_events USING btree (occurred_at);

CREATE INDEX account_events_subject ON public.account_events USING btree (subject, event_id DESC);

CREATE INDEX account_exports_expiry ON public.account_exports USING btree (expires_at);

CREATE INDEX account_exports_pending ON public.account_exports USING btree (created_at) WHERE ((size_bytes IS NULL) AND (error IS NULL));

CREATE INDEX account_tokens_expiry ON public.account_tokens USING btree (expires_at);

CREATE INDEX account_tokens_user ON public.account_tokens USING btree (user_id, purpose);

CREATE INDEX archived_playback_receipts_device ON public.archived_playback_receipts USING btree (device_id);

CREATE INDEX archived_playback_receipts_item ON public.archived_playback_receipts USING btree (item_id);

CREATE INDEX archived_playback_receipts_retention ON public.archived_playback_receipts USING btree (archived_at, user_id, batch_id);

CREATE UNIQUE INDEX bound_library_roots ON public.library_roots USING btree (absolute_path) WHERE (detached_at IS NULL);

CREATE INDEX catalog_batch_preview_actor ON public.catalog_batch_previews USING btree (actor, created_at);

CREATE INDEX catalog_batch_preview_expiry ON public.catalog_batch_previews USING btree (created_at);

CREATE INDEX catalog_discovery_library ON public.catalog_items USING btree (library_id, discovery_title, item_id) WHERE (NOT hidden);

CREATE INDEX catalog_discovery_order ON public.catalog_items USING btree (discovery_title, item_id) WHERE (NOT hidden);

CREATE INDEX catalog_discovery_terms ON public.catalog_items USING gin (public.discovery_short_terms(discovery_document)) WHERE (NOT hidden);

CREATE INDEX catalog_discovery_text ON public.catalog_items USING gin (discovery_document public.gin_trgm_ops) WHERE (NOT hidden);

CREATE INDEX catalog_duplicate_key ON public.catalog_items USING btree (library_id, title_key, item_id);

CREATE INDEX catalog_library_page ON public.catalog_items USING btree (library_id, title_key, item_id);

CREATE INDEX catalog_operations_page ON public.catalog_items USING btree (library_id, item_id);

CREATE INDEX catalog_series_volume ON public.item_entities USING btree (entity_id, volume, item_id) WHERE (volume IS NOT NULL);

CREATE INDEX catalog_title_page ON public.catalog_items USING btree (title_key, item_id);

CREATE INDEX catalog_work ON public.catalog_items USING btree (work_id) WHERE (NOT hidden);

CREATE INDEX credential_families_device ON public.credential_families USING btree (device_id, family_id);

CREATE INDEX credential_families_expiry ON public.credential_families USING btree (expires_at);

CREATE UNIQUE INDEX credentials_current_family ON public.credentials USING btree (family_id) WHERE (consumed_at IS NULL);

CREATE UNIQUE INDEX derived_active_key ON public.derived_outputs USING btree (cache_key) WHERE ((retired_at IS NULL) AND (NOT detached));

CREATE INDEX derived_files_by_job ON public.derived_files USING btree (job_id, kind, origin_ms);

CREATE INDEX derived_files_superseded ON public.derived_files USING btree (superseded_at) WHERE (superseded_at IS NOT NULL);

CREATE INDEX derived_jobs_queue ON public.scan_jobs USING btree (kind, priority DESC, available_at, job_id) WHERE ((kind <> 'scan'::text) AND (state = ANY (ARRAY['queued'::text, 'retry_wait'::text])));

CREATE INDEX derived_output_age ON public.derived_outputs USING btree (used_at, job_id) WHERE (retired_at IS NULL);

CREATE INDEX devices_active_plugin ON public.devices USING btree (plugin_id) WHERE ((plugin_id IS NOT NULL) AND (revoked_at IS NULL));

CREATE INDEX devices_user_active ON public.devices USING btree (user_id) WHERE (revoked_at IS NULL);

CREATE INDEX devices_user_created_page ON public.devices USING btree (user_id, created_at, device_id);

CREATE INDEX devices_visible ON public.devices USING btree (user_id, created_at, device_id) WHERE (removed_at IS NULL);

CREATE INDEX download_leases_expiry ON public.download_leases USING btree (expires_at);

CREATE INDEX download_transfers_account ON public.download_transfers USING btree (user_id, device_id, version_id);

CREATE INDEX download_transfers_edge ON public.download_transfers USING btree (edge_id, boot_id, worker_pid, worker_start);

CREATE INDEX feedback_inbox ON public.feedback USING btree (status, category, created_at DESC, feedback_id DESC);

CREATE INDEX feedback_notifications_expiry ON public.feedback_notifications USING btree (created_at, notification_id);

CREATE INDEX feedback_notifications_inbox ON public.feedback_notifications USING btree (user_id, notification_id);

CREATE INDEX feedback_retention ON public.feedback USING btree (updated_at, feedback_id);

CREATE INDEX feedback_user_recent ON public.feedback USING btree (user_id, created_at DESC);

CREATE UNIQUE INDEX geetest_avatar_permit ON public.geetest_receipts USING btree (upload_hash) WHERE (upload_hash IS NOT NULL);

CREATE INDEX geetest_receipt_expiry ON public.geetest_receipts USING btree (expires_at);

CREATE INDEX hidden_job_records_by_job ON public.hidden_job_records USING btree (job_id);

CREATE INDEX important_account_events ON public.account_events USING btree (event_id DESC) WHERE (NOT public.routine_account_event(action));

CREATE INDEX invitations_by_group ON public.invitations USING btree (group_id) WHERE ((group_id IS NOT NULL) AND (revoked_at IS NULL));

CREATE INDEX invitations_created ON public.invitations USING btree (created_at DESC, invite_id);

CREATE INDEX invite_batches_pending_group ON public.invite_batches USING btree (group_id) WHERE ((group_id IS NOT NULL) AND (cancelled_at IS NULL) AND (generated < quantity));

CREATE INDEX invite_batches_recent ON public.invite_batches USING btree (created_at DESC, batch_id);

CREATE INDEX item_entities_entity ON public.item_entities USING btree (entity_id, item_id);

CREATE INDEX libraries_name_page ON public.libraries USING btree (NORMALIZE(name, NFC) COLLATE public.library_name_order, library_id);

CREATE INDEX library_grants_library ON public.library_grants USING btree (library_id);

CREATE INDEX library_roots_library ON public.library_roots USING btree (library_id, root_id);

CREATE INDEX media_chapters_timeline ON public.media_chapters USING btree (version_id, start_ms, chapter_id);

CREATE INDEX media_contents_pending_snapshot ON public.media_contents USING btree (sha256, size_bytes) INCLUDE (snapshot_installed) WHERE (snapshot_installed IS NOT TRUE);

CREATE INDEX media_covers_object ON public.media_covers USING btree (sha256, size_bytes, extension);

CREATE INDEX media_tracks_object ON public.media_tracks USING btree (sha256, size_bytes);

CREATE INDEX media_versions_newest ON public.media_versions USING btree (created_at DESC, item_id);

CREATE UNIQUE INDEX membership_daily_claim ON public.membership_point_events USING btree (user_id, kind, reward_date) WHERE (reward_date IS NOT NULL);

CREATE INDEX membership_events_by_time ON public.membership_point_events USING btree (created_at);

CREATE INDEX membership_point_events_recent ON public.membership_point_events USING btree (user_id, created_at DESC, idempotency_key DESC);

CREATE INDEX notification_delivery_queue ON public.notification_deliveries USING btree (due_at, notification_id) WHERE (state = ANY (ARRAY['queued'::text, 'sending'::text]));

CREATE UNIQUE INDEX one_default_access_group ON public.access_groups USING btree (is_default) WHERE is_default;

CREATE INDEX playback_batches_session ON public.playback_batches USING btree (session_id, batch_id);

CREATE INDEX playback_conflicts_page ON public.playback_conflicts USING btree (user_id, committed_at DESC, conflict_id DESC);

CREATE INDEX playback_derived_refs ON public.playback_sessions USING btree (target_job_id, active_until) WHERE ((NOT closed) AND (target_job_id IS NOT NULL));

CREATE INDEX playback_events_export_order ON public.playback_events USING btree (user_id, event_id) WHERE (entry IS NOT NULL);

CREATE INDEX playback_events_operations_window ON public.playback_events USING btree (committed_at) WHERE (entry IS NOT NULL);

CREATE INDEX playback_events_session_batch ON public.playback_events USING btree (session_id, batch_id);

CREATE INDEX playback_history_page ON public.playback_events USING btree (user_id, item_id, committed_at DESC, event_id DESC) WHERE (entry IS NOT NULL);

CREATE INDEX playback_sessions_device_open ON public.playback_sessions USING btree (device_id) WHERE (NOT closed);

CREATE INDEX playback_sessions_retention ON public.playback_sessions USING btree (sync_deadline_at, session_id);

CREATE INDEX playback_sessions_user_open ON public.playback_sessions USING btree (user_id, item_id) WHERE (NOT closed);

CREATE INDEX playback_user_active ON public.playback_sessions USING btree (user_id, active_until) WHERE (NOT closed);

CREATE INDEX playback_user_listening_time ON public.playback_events USING btree (user_id, committed_at) INCLUDE (listened_ms) WHERE (entry IS NOT NULL);

CREATE INDEX reader_email_outbox_discard ON public.reader_email_outbox USING btree (discard_at, message_id);

CREATE INDEX reader_email_outbox_due ON public.reader_email_outbox USING btree (((kind = 'verify'::text)) DESC, due_at, message_id) WHERE (finished_at IS NULL);

CREATE INDEX registration_codes_cleanup ON public.registration_codes USING btree (valid_until);

CREATE INDEX removed_routine_events ON public.account_events USING btree (event_id) WHERE (public.routine_account_event(action) AND hidden_from_audit AND (hidden_from_subject OR (subject IS NULL)));

CREATE INDEX routine_account_events_expiry ON public.account_events USING btree (occurred_at) WHERE public.routine_account_event(action);

CREATE INDEX scan_inventory_dirs_page ON public.scan_inventory_dirs USING btree (job_id, root_id, dir_id);

CREATE INDEX scan_inventory_dirs_pending ON public.scan_inventory_dirs USING btree (job_id, root_id, dir_id) WHERE (NOT done);

CREATE INDEX scan_inventory_groups_dir ON public.scan_inventory_groups USING btree (dir_id);

CREATE INDEX scan_inventory_groups_moves ON public.scan_inventory_groups USING btree (job_id, root_id, move_identity) WHERE (origin_id IS NOT NULL);

CREATE INDEX scan_inventory_groups_page ON public.scan_inventory_groups USING btree (job_id, root_id, group_id);

CREATE UNIQUE INDEX scan_inventory_root_dir ON public.scan_inventory_dirs USING btree (job_id, root_id) WHERE (parent_id IS NULL);

CREATE INDEX scan_jobs_changes_page ON public.scan_jobs USING btree (submitted_at DESC, job_id DESC) WHERE (NOT quiet);

CREATE INDEX scan_jobs_download_archives ON public.scan_jobs USING btree (version_id, ended_at DESC, job_id DESC) WHERE ((mode = 'mp4'::text) AND (state = 'succeeded'::text));

CREATE INDEX scan_jobs_expiry ON public.scan_jobs USING btree (lease_until, job_id) WHERE (slot IS NOT NULL);

CREATE UNIQUE INDEX scan_jobs_library_active ON public.scan_jobs USING btree (library_id) WHERE ((kind = 'scan'::text) AND (state = ANY (ARRAY['running'::text, 'cancel_requested'::text])));

CREATE INDEX scan_jobs_library_page ON public.scan_jobs USING btree (library_id, submitted_at DESC, job_id DESC);

CREATE INDEX scan_jobs_owner_queue ON public.scan_jobs USING btree (requested_by, kind) WHERE (state = ANY (ARRAY['queued'::text, 'retry_wait'::text]));

CREATE INDEX scan_jobs_page ON public.scan_jobs USING btree (submitted_at DESC, job_id DESC);

CREATE INDEX scan_jobs_queue ON public.scan_jobs USING btree (priority DESC, available_at, job_id) WHERE (state = ANY (ARRAY['queued'::text, 'retry_wait'::text]));

CREATE UNIQUE INDEX scan_jobs_slot ON public.scan_jobs USING btree (slot) WHERE (slot IS NOT NULL);

CREATE INDEX scan_location_history_lookup ON public.scan_location_history USING btree (location_id, generation);

CREATE UNIQUE INDEX scan_locations_claimed_path ON public.scan_locations USING btree (root_id, relative_path) WHERE path_claimed;

CREATE INDEX scan_locations_move ON public.scan_locations USING btree (root_id, move_identity) WHERE (move_identity IS NOT NULL);

CREATE INDEX user_bookmarks_export_order ON public.user_bookmarks USING btree (user_id, bookmark_id);

CREATE INDEX user_bookmarks_page ON public.user_bookmarks USING btree (user_id, item_id, updated_at DESC, bookmark_id DESC);

CREATE INDEX user_presence_expiry ON public.user_presence USING btree (seen_at);

CREATE INDEX user_progress_recent ON public.user_progress USING btree (user_id, last_confirmed_at DESC NULLS LAST, item_id) WHERE ("position" IS NOT NULL);

CREATE INDEX user_shelf_page ON public.user_shelf USING btree (user_id, added_at DESC, item_id DESC);

CREATE INDEX users_legacy_login_name ON public.users USING btree (username COLLATE public.library_name_order) WHERE legacy_name_collision;

CREATE UNIQUE INDEX users_login_name ON public.users USING btree (username COLLATE public.library_name_order) WHERE (NOT legacy_name_collision);

CREATE INDEX users_membership_expiry ON public.users USING btree (membership_expires_at, user_id) WHERE ((membership_expires_at IS NOT NULL) AND (NOT is_operator) AND (erased_at IS NULL));

CREATE INDEX users_name_lookup ON public.users USING btree (username COLLATE public.library_name_order);

CREATE INDEX version_snapshot_faults_object ON public.version_snapshot_faults USING btree (sha256, size_bytes);

CREATE TRIGGER abs_import_account_erasure AFTER UPDATE OF erased_at ON public.users FOR EACH ROW WHEN (((new.erased_at IS NOT NULL) AND (old.erased_at IS NULL))) EXECUTE FUNCTION public.erase_abs_import_listening();

CREATE TRIGGER account_collections_erasure AFTER UPDATE OF erased_at ON public.users FOR EACH ROW WHEN (((new.erased_at IS NOT NULL) AND (old.erased_at IS NULL))) EXECUTE FUNCTION public.erase_user_collections();

CREATE TRIGGER clean_reader_email_on_user_update AFTER UPDATE OF erased_at, disabled_at, membership_expires_at ON public.users FOR EACH ROW EXECUTE FUNCTION public.clean_reader_email_on_user_update();

CREATE TRIGGER derived_file_usage AFTER INSERT OR DELETE ON public.derived_files FOR EACH ROW EXECUTE FUNCTION public.account_derived_storage();

CREATE TRIGGER derived_staging_usage AFTER INSERT OR DELETE ON public.derived_staging FOR EACH ROW EXECUTE FUNCTION public.account_derived_storage();

CREATE TRIGGER erase_access_groups AFTER UPDATE OF erased_at ON public.users FOR EACH ROW WHEN (((old.erased_at IS NULL) AND (new.erased_at IS NOT NULL))) EXECUTE FUNCTION public.forget_access_groups();

CREATE TRIGGER erase_avatar AFTER UPDATE OF erased_at ON public.users FOR EACH ROW WHEN (((old.erased_at IS NULL) AND (new.erased_at IS NOT NULL))) EXECUTE FUNCTION public.forget_avatar();

CREATE TRIGGER erase_job_records AFTER UPDATE OF erased_at ON public.users FOR EACH ROW WHEN (((old.erased_at IS NULL) AND (new.erased_at IS NOT NULL))) EXECUTE FUNCTION public.forget_job_records();

CREATE TRIGGER erase_operations_data AFTER UPDATE OF erased_at ON public.users FOR EACH ROW WHEN (((old.erased_at IS NULL) AND (new.erased_at IS NOT NULL))) EXECUTE FUNCTION public.erase_operations_data();

CREATE TRIGGER initialize_group_limits AFTER INSERT ON public.access_groups FOR EACH ROW EXECUTE FUNCTION public.initialize_group_limits();

CREATE TRIGGER item_publication BEFORE INSERT OR UPDATE OF publication, hidden ON public.catalog_items FOR EACH ROW EXECUTE FUNCTION public.sync_item_publication();

CREATE TRIGGER playback_device_revoked AFTER UPDATE OF revoked_at ON public.devices FOR EACH ROW WHEN (((old.revoked_at IS NULL) AND (new.revoked_at IS NOT NULL))) EXECUTE FUNCTION public.close_revoked_playback_device();

CREATE TRIGGER progress_confirmation BEFORE INSERT OR UPDATE OF "position" ON public.user_progress FOR EACH ROW WHEN ((new."position" IS NOT NULL)) EXECUTE FUNCTION public.stamp_confirmed_progress();

CREATE TRIGGER release_download_group AFTER DELETE ON public.library_downloaders FOR EACH ROW EXECUTE FUNCTION public.release_download_group();

CREATE TRIGGER reserve_legacy_login_name BEFORE INSERT ON public.users FOR EACH ROW EXECUTE FUNCTION public.reserve_legacy_login_name();

CREATE TRIGGER restricted_item AFTER UPDATE OF hidden ON public.catalog_items FOR EACH ROW WHEN ((new.hidden AND (NOT old.hidden))) EXECUTE FUNCTION public.release_hidden_item();

CREATE TRIGGER restricted_library AFTER DELETE OR UPDATE OF can_read, can_play ON public.library_grants FOR EACH ROW EXECUTE FUNCTION public.release_restricted_library();

CREATE TRIGGER scan_jobs_parameters_digest BEFORE INSERT OR UPDATE OF kind, library_id, mode, generation_spec, target_root_id ON public.scan_jobs FOR EACH ROW EXECUTE FUNCTION public.digest_job_parameters();

ALTER TABLE ONLY public.abs_import_batches
    ADD CONSTRAINT abs_import_batches_retry_of_fkey FOREIGN KEY (retry_of) REFERENCES public.abs_import_batches(batch_id);

ALTER TABLE ONLY public.abs_import_items
    ADD CONSTRAINT abs_import_items_item_id_first_version_fkey FOREIGN KEY (item_id, first_version) REFERENCES public.media_versions(item_id, version_id);

ALTER TABLE ONLY public.abs_import_items
    ADD CONSTRAINT abs_import_items_item_id_last_version_fkey FOREIGN KEY (item_id, last_version) REFERENCES public.media_versions(item_id, version_id);

ALTER TABLE ONLY public.abs_import_items
    ADD CONSTRAINT abs_import_items_source_instance_source_library_fkey FOREIGN KEY (source_instance, source_library) REFERENCES public.abs_import_libraries(source_instance, source_library);

ALTER TABLE ONLY public.abs_import_libraries
    ADD CONSTRAINT abs_import_libraries_target_library_fkey FOREIGN KEY (target_library) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.abs_import_listening
    ADD CONSTRAINT abs_import_listening_source_instance_source_item_fkey FOREIGN KEY (source_instance, source_item) REFERENCES public.abs_import_items(source_instance, source_item);

ALTER TABLE ONLY public.abs_import_listening
    ADD CONSTRAINT abs_import_listening_source_instance_source_user_fkey FOREIGN KEY (source_instance, source_user) REFERENCES public.abs_import_users(source_instance, source_user);

ALTER TABLE ONLY public.abs_import_listening
    ADD CONSTRAINT abs_import_listening_source_version_fkey FOREIGN KEY (source_version) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.abs_import_locations
    ADD CONSTRAINT abs_import_locations_batch_id_fkey FOREIGN KEY (batch_id) REFERENCES public.abs_import_batches(batch_id);

ALTER TABLE ONLY public.abs_import_locations
    ADD CONSTRAINT abs_import_locations_source_instance_source_item_source_ve_fkey FOREIGN KEY (source_instance, source_item, source_version) REFERENCES public.abs_import_versions(source_instance, source_item, source_version);

ALTER TABLE ONLY public.abs_import_results
    ADD CONSTRAINT abs_import_results_batch_id_fkey FOREIGN KEY (batch_id) REFERENCES public.abs_import_batches(batch_id);

ALTER TABLE ONLY public.abs_import_users
    ADD CONSTRAINT abs_import_users_target_user_fkey FOREIGN KEY (target_user) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.abs_import_versions
    ADD CONSTRAINT abs_import_versions_source_instance_source_item_fkey FOREIGN KEY (source_instance, source_item) REFERENCES public.abs_import_items(source_instance, source_item);

ALTER TABLE ONLY public.abs_import_versions
    ADD CONSTRAINT abs_import_versions_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.access_group_limits
    ADD CONSTRAINT access_group_limits_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.access_groups(group_id);

ALTER TABLE ONLY public.access_group_members
    ADD CONSTRAINT access_group_members_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.access_groups(group_id);

ALTER TABLE ONLY public.access_group_members
    ADD CONSTRAINT access_group_members_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.access_group_rights
    ADD CONSTRAINT access_group_rights_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.access_groups(group_id);

ALTER TABLE ONLY public.access_group_rights
    ADD CONSTRAINT access_group_rights_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.account_avatars
    ADD CONSTRAINT account_avatars_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.account_events
    ADD CONSTRAINT account_events_actor_fkey FOREIGN KEY (actor) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.account_events
    ADD CONSTRAINT account_events_subject_fkey FOREIGN KEY (subject) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.account_export_chunks
    ADD CONSTRAINT account_export_chunks_export_id_fkey FOREIGN KEY (export_id) REFERENCES public.account_exports(export_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.account_exports
    ADD CONSTRAINT account_exports_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.account_tokens
    ADD CONSTRAINT account_tokens_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.archived_playback_receipts
    ADD CONSTRAINT archived_playback_receipts_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.devices(device_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.archived_playback_receipts
    ADD CONSTRAINT archived_playback_receipts_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.archived_playback_receipts
    ADD CONSTRAINT archived_playback_receipts_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.catalog_batch_previews
    ADD CONSTRAINT catalog_batch_previews_actor_fkey FOREIGN KEY (actor) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.catalog_batch_previews
    ADD CONSTRAINT catalog_batch_previews_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id);

ALTER TABLE ONLY public.catalog_batch_previews
    ADD CONSTRAINT catalog_batch_previews_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.catalog_batch_results
    ADD CONSTRAINT catalog_batch_results_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.catalog_batch_results
    ADD CONSTRAINT catalog_batch_results_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id);

ALTER TABLE ONLY public.catalog_items
    ADD CONSTRAINT catalog_items_item_id_version_id_fkey FOREIGN KEY (item_id, version_id) REFERENCES public.media_versions(item_id, version_id);

ALTER TABLE ONLY public.catalog_items
    ADD CONSTRAINT catalog_items_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.catalog_items
    ADD CONSTRAINT catalog_items_version_id_cover_id_fkey FOREIGN KEY (version_id, cover_id) REFERENCES public.media_covers(version_id, cover_id);

ALTER TABLE ONLY public.catalog_receipts
    ADD CONSTRAINT catalog_receipts_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.devices(device_id);

ALTER TABLE ONLY public.catalog_receipts
    ADD CONSTRAINT catalog_receipts_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.credential_families
    ADD CONSTRAINT credential_families_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.devices(device_id);

ALTER TABLE ONLY public.credentials
    ADD CONSTRAINT credentials_family_id_fkey FOREIGN KEY (family_id) REFERENCES public.credential_families(family_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.derived_files
    ADD CONSTRAINT derived_files_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.derived_outputs(job_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.derived_files
    ADD CONSTRAINT derived_files_job_id_generation_fkey FOREIGN KEY (job_id, generation) REFERENCES public.scan_attempts(job_id, generation);

ALTER TABLE ONLY public.derived_files
    ADD CONSTRAINT derived_files_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.media_tracks(track_id);

ALTER TABLE ONLY public.derived_outputs
    ADD CONSTRAINT derived_outputs_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id);

ALTER TABLE ONLY public.derived_outputs
    ADD CONSTRAINT derived_snapshot FOREIGN KEY (snapshot_id) REFERENCES public.derived_files(file_id) DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE ONLY public.derived_staging
    ADD CONSTRAINT derived_staging_job_id_generation_fkey FOREIGN KEY (job_id, generation) REFERENCES public.scan_attempts(job_id, generation);

ALTER TABLE ONLY public.devices
    ADD CONSTRAINT devices_plugin_id_fkey FOREIGN KEY (plugin_id) REFERENCES public.builtin_plugins(id);

ALTER TABLE ONLY public.devices
    ADD CONSTRAINT devices_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.download_leases
    ADD CONSTRAINT download_leases_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.devices(device_id);

ALTER TABLE ONLY public.download_leases
    ADD CONSTRAINT download_leases_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.download_leases
    ADD CONSTRAINT download_leases_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.feedback
    ADD CONSTRAINT feedback_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.feedback
    ADD CONSTRAINT feedback_item_id_media_version_id_fkey FOREIGN KEY (item_id, media_version_id) REFERENCES public.media_versions(item_id, version_id);

ALTER TABLE ONLY public.feedback
    ADD CONSTRAINT feedback_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id);

ALTER TABLE ONLY public.feedback_notifications
    ADD CONSTRAINT feedback_notifications_feedback_id_fkey FOREIGN KEY (feedback_id) REFERENCES public.feedback(feedback_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.feedback_notifications
    ADD CONSTRAINT feedback_notifications_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.feedback
    ADD CONSTRAINT feedback_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.hidden_job_records
    ADD CONSTRAINT hidden_job_records_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.hidden_job_records
    ADD CONSTRAINT hidden_job_records_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.individual_grants
    ADD CONSTRAINT individual_grants_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.individual_grants
    ADD CONSTRAINT individual_grants_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_batch_id_fkey FOREIGN KEY (batch_id) REFERENCES public.invite_batches(batch_id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.access_groups(group_id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.invite_batches
    ADD CONSTRAINT invite_batches_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.invite_batches
    ADD CONSTRAINT invite_batches_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.access_groups(group_id);

ALTER TABLE ONLY public.invite_batches
    ADD CONSTRAINT invite_batches_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.item_entities
    ADD CONSTRAINT item_entities_entity_id_fkey FOREIGN KEY (entity_id) REFERENCES public.named_entities(entity_id);

ALTER TABLE ONLY public.item_entities
    ADD CONSTRAINT item_entities_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.library_downloaders
    ADD CONSTRAINT library_downloaders_user_id_library_id_fkey FOREIGN KEY (user_id, library_id) REFERENCES public.library_grants(user_id, library_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.library_grants
    ADD CONSTRAINT library_grants_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.library_grants
    ADD CONSTRAINT library_grants_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.library_roots
    ADD CONSTRAINT library_roots_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.media_chapters
    ADD CONSTRAINT media_chapters_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.media_covers
    ADD CONSTRAINT media_covers_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.media_formats
    ADD CONSTRAINT media_formats_sha256_size_bytes_fkey FOREIGN KEY (sha256, size_bytes) REFERENCES public.media_contents(sha256, size_bytes);

ALTER TABLE ONLY public.media_tracks
    ADD CONSTRAINT media_tracks_sha256_size_bytes_fkey FOREIGN KEY (sha256, size_bytes) REFERENCES public.media_contents(sha256, size_bytes);

ALTER TABLE ONLY public.media_tracks
    ADD CONSTRAINT media_tracks_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.media_versions
    ADD CONSTRAINT media_versions_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.membership_point_events
    ADD CONSTRAINT membership_point_events_actor_fkey FOREIGN KEY (actor) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.membership_point_events
    ADD CONSTRAINT membership_point_events_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.notification_attempts
    ADD CONSTRAINT notification_attempts_notification_id_fkey FOREIGN KEY (notification_id) REFERENCES public.notification_deliveries(notification_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.notification_deliveries
    ADD CONSTRAINT notification_deliveries_notification_id_fkey FOREIGN KEY (notification_id) REFERENCES public.feedback_notifications(notification_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.playback_batches
    ADD CONSTRAINT playback_batches_session_id_fkey FOREIGN KEY (session_id) REFERENCES public.playback_sessions(session_id);

ALTER TABLE ONLY public.playback_batches
    ADD CONSTRAINT playback_batches_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.playback_branch_progress
    ADD CONSTRAINT playback_branch_progress_session_id_fkey FOREIGN KEY (session_id) REFERENCES public.playback_sessions(session_id);

ALTER TABLE ONLY public.playback_conflicts
    ADD CONSTRAINT playback_conflicts_user_id_batch_id_fkey FOREIGN KEY (user_id, batch_id) REFERENCES public.playback_batches(user_id, batch_id);

ALTER TABLE ONLY public.playback_events
    ADD CONSTRAINT playback_events_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.playback_events
    ADD CONSTRAINT playback_events_session_id_fkey FOREIGN KEY (session_id) REFERENCES public.playback_sessions(session_id);

ALTER TABLE ONLY public.playback_events
    ADD CONSTRAINT playback_events_user_id_batch_id_fkey FOREIGN KEY (user_id, batch_id) REFERENCES public.playback_batches(user_id, batch_id) DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE ONLY public.playback_events
    ADD CONSTRAINT playback_events_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.playback_sessions
    ADD CONSTRAINT playback_sessions_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.devices(device_id);

ALTER TABLE ONLY public.playback_sessions
    ADD CONSTRAINT playback_sessions_item_id_version_id_fkey FOREIGN KEY (item_id, version_id) REFERENCES public.media_versions(item_id, version_id);

ALTER TABLE ONLY public.playback_sessions
    ADD CONSTRAINT playback_sessions_target_job_id_fkey FOREIGN KEY (target_job_id) REFERENCES public.derived_outputs(job_id) ON DELETE SET NULL;

ALTER TABLE ONLY public.playback_sessions
    ADD CONSTRAINT playback_sessions_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.reader_email_outbox
    ADD CONSTRAINT reader_email_outbox_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.reader_email(user_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.reader_email
    ADD CONSTRAINT reader_email_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_attempts
    ADD CONSTRAINT scan_attempts_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id);

ALTER TABLE ONLY public.scan_file_cache
    ADD CONSTRAINT scan_file_cache_root_id_fkey FOREIGN KEY (root_id) REFERENCES public.library_roots(root_id);

ALTER TABLE ONLY public.scan_file_cache
    ADD CONSTRAINT scan_file_cache_sha256_size_bytes_fkey FOREIGN KEY (sha256, size_bytes) REFERENCES public.media_contents(sha256, size_bytes);

ALTER TABLE ONLY public.scan_inventory_dirs
    ADD CONSTRAINT scan_inventory_dirs_job_id_root_id_fkey FOREIGN KEY (job_id, root_id) REFERENCES public.scan_inventory_work(job_id, root_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_inventory_dirs
    ADD CONSTRAINT scan_inventory_dirs_parent_id_fkey FOREIGN KEY (parent_id) REFERENCES public.scan_inventory_dirs(dir_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_inventory_groups
    ADD CONSTRAINT scan_inventory_groups_dir_id_fkey FOREIGN KEY (dir_id) REFERENCES public.scan_inventory_dirs(dir_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_inventory_groups
    ADD CONSTRAINT scan_inventory_groups_job_id_root_id_fkey FOREIGN KEY (job_id, root_id) REFERENCES public.scan_inventory_work(job_id, root_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_inventory_groups
    ADD CONSTRAINT scan_inventory_groups_origin_id_fkey FOREIGN KEY (origin_id) REFERENCES public.scan_locations(location_id);

ALTER TABLE ONLY public.scan_inventory_tracks
    ADD CONSTRAINT scan_inventory_tracks_dir_id_fkey FOREIGN KEY (dir_id) REFERENCES public.scan_inventory_dirs(dir_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_inventory_work
    ADD CONSTRAINT scan_inventory_work_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_inventory_work
    ADD CONSTRAINT scan_inventory_work_root_id_fkey FOREIGN KEY (root_id) REFERENCES public.library_roots(root_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_jobs
    ADD CONSTRAINT scan_jobs_library_id_fkey FOREIGN KEY (library_id) REFERENCES public.libraries(library_id);

ALTER TABLE ONLY public.scan_jobs
    ADD CONSTRAINT scan_jobs_library_id_target_root_id_fkey FOREIGN KEY (library_id, target_root_id) REFERENCES public.library_roots(library_id, root_id);

ALTER TABLE ONLY public.scan_jobs
    ADD CONSTRAINT scan_jobs_requested_by_fkey FOREIGN KEY (requested_by) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.scan_jobs
    ADD CONSTRAINT scan_jobs_retry_of_job_id_fkey FOREIGN KEY (retry_of_job_id) REFERENCES public.scan_jobs(job_id);

ALTER TABLE ONLY public.scan_jobs
    ADD CONSTRAINT scan_jobs_target_item_id_fkey FOREIGN KEY (target_item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.scan_jobs
    ADD CONSTRAINT scan_jobs_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.scan_location_history
    ADD CONSTRAINT scan_location_history_location_id_fkey FOREIGN KEY (location_id) REFERENCES public.scan_locations(location_id);

ALTER TABLE ONLY public.scan_location_history
    ADD CONSTRAINT scan_location_history_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id);

ALTER TABLE ONLY public.scan_locations
    ADD CONSTRAINT scan_locations_item_id_version_id_fkey FOREIGN KEY (item_id, version_id) REFERENCES public.media_versions(item_id, version_id);

ALTER TABLE ONLY public.scan_locations
    ADD CONSTRAINT scan_locations_library_id_item_id_fkey FOREIGN KEY (library_id, item_id) REFERENCES public.catalog_items(library_id, item_id);

ALTER TABLE ONLY public.scan_locations
    ADD CONSTRAINT scan_locations_library_id_root_id_fkey FOREIGN KEY (library_id, root_id) REFERENCES public.library_roots(library_id, root_id);

ALTER TABLE ONLY public.scan_object_claims
    ADD CONSTRAINT scan_object_claims_job_id_generation_fkey FOREIGN KEY (job_id, generation) REFERENCES public.scan_attempts(job_id, generation);

ALTER TABLE ONLY public.scan_run_files
    ADD CONSTRAINT scan_run_files_job_id_root_id_execution_generation_fkey FOREIGN KEY (job_id, root_id, execution_generation) REFERENCES public.scan_runs(job_id, root_id, execution_generation) ON DELETE CASCADE;

ALTER TABLE ONLY public.scan_runs
    ADD CONSTRAINT scan_runs_job_id_execution_generation_fkey FOREIGN KEY (job_id, execution_generation) REFERENCES public.scan_attempts(job_id, generation);

ALTER TABLE ONLY public.scan_runs
    ADD CONSTRAINT scan_runs_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.scan_jobs(job_id);

ALTER TABLE ONLY public.scan_runs
    ADD CONSTRAINT scan_runs_root_id_fkey FOREIGN KEY (root_id) REFERENCES public.library_roots(root_id);

ALTER TABLE ONLY public.site_rules
    ADD CONSTRAINT site_rules_default_group_id_fkey FOREIGN KEY (default_group_id) REFERENCES public.access_groups(group_id);

ALTER TABLE ONLY public.user_bookmarks
    ADD CONSTRAINT user_bookmarks_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.user_bookmarks
    ADD CONSTRAINT user_bookmarks_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.user_collections
    ADD CONSTRAINT user_collections_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.user_completion
    ADD CONSTRAINT user_completion_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.user_completion
    ADD CONSTRAINT user_completion_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.user_presence
    ADD CONSTRAINT user_presence_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.devices(device_id);

ALTER TABLE ONLY public.user_presence
    ADD CONSTRAINT user_presence_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.user_progress
    ADD CONSTRAINT user_progress_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.user_progress
    ADD CONSTRAINT user_progress_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.user_shelf
    ADD CONSTRAINT user_shelf_item_id_fkey FOREIGN KEY (item_id) REFERENCES public.catalog_items(item_id);

ALTER TABLE ONLY public.user_shelf
    ADD CONSTRAINT user_shelf_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(user_id);

ALTER TABLE ONLY public.version_snapshot_faults
    ADD CONSTRAINT version_snapshot_faults_sha256_size_bytes_fkey FOREIGN KEY (sha256, size_bytes) REFERENCES public.media_contents(sha256, size_bytes) ON DELETE CASCADE;

ALTER TABLE ONLY public.version_snapshot_faults
    ADD CONSTRAINT version_snapshot_faults_version_id_fkey FOREIGN KEY (version_id) REFERENCES public.media_versions(version_id) ON DELETE CASCADE;

REVOKE ALL ON FUNCTION public.account_limits(account_id uuid) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.apply_access_groups(affected uuid[]) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.bind_scan_directory(actor uuid, existing uuid, new_name text, folder text, dev text, ino text, stamp uuid, parent text) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.clean_reader_email_on_user_update() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.decide_account_closure(subject uuid, erase boolean) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.detach_scan_directory(actor uuid, lib uuid, bound uuid) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.erase_abs_import_listening() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.erase_reader_account(subject uuid) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.erase_user_collections() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.expire_account_resources() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.expire_catalog_batch_previews() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.expire_membership_account() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.expire_operations_resources() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.expire_routine_events() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.expire_user_presence() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.forget_access_groups() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.forget_avatar() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.forget_job_records() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.initialize_group_limits() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.lock_catalog_batch_actor(actor_id uuid, library uuid) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.maintain_reader_email_outbox() FROM PUBLIC;

REVOKE ALL ON FUNCTION public.remove_invitation_records(whole_batch uuid, codes uuid[]) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.run_account_export() FROM PUBLIC;

-- Initial rows equivalent to replaying migrations 0001 through 0049.
-- Generate the default group ID and timestamp separately for each installation.
INSERT INTO public.scan_limits DEFAULT VALUES;
INSERT INTO public.derived_usage DEFAULT VALUES;
INSERT INTO public.operations_queue DEFAULT VALUES;
INSERT INTO public.smtp_settings DEFAULT VALUES;
INSERT INTO public.builtin_plugins (id) VALUES ('audiobookshelf');
INSERT INTO public.audit_policy DEFAULT VALUES;
INSERT INTO public.access_groups (name, is_default) VALUES ('默认角色组', true);
INSERT INTO public.access_group_limits (
    group_id, device_limit, playback_limit, download_limit, download_seconds,
    scan_queue, transcode_queue, sync_batch, admin_batch
)
SELECT group_id, 20, 8, 3, 300, 64, 32, 100, 20
FROM public.access_groups WHERE is_default;
INSERT INTO public.site_rules (default_group_id, version)
SELECT group_id, 2 FROM public.access_groups WHERE is_default;
INSERT INTO public.geetest_settings (policy) VALUES ('{
    "scenes":{"login":null,"join":null,"registration_code":null,"invite":null,"recover":null,"avatar":null},
    "login_after":0,"invite_after":0,"language":"auto","timeout_ms":10000,
    "hide_success":true,"outside_close":true,"check_ip":false
}');
