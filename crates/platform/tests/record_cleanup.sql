-- Only for an isolated, migrated database. No fixture rows survive this test.
BEGIN;
SET LOCAL plpgsql.check_asserts = on;
DO $$
DECLARE
    actor uuid := gen_random_uuid();
    reader uuid := gen_random_uuid();
    role_id uuid := (SELECT group_id FROM access_groups WHERE is_default);
    batch uuid := gen_random_uuid();
    pending uuid := gen_random_uuid();
    legacy uuid := gen_random_uuid();
    used uuid := gen_random_uuid();
    revoked uuid := gen_random_uuid();
    active uuid := gen_random_uuid();
    held uuid := gen_random_uuid();
    ids uuid[] := ARRAY[used,revoked,active,held,legacy];
BEGIN
    INSERT INTO users(user_id,username,password_hash) VALUES
        (actor,'test-'||actor,'$argon2id$test'), (reader,'test-'||reader,'$argon2id$test');
    INSERT INTO access_group_members(group_id,user_id) VALUES(role_id,reader);
    INSERT INTO invite_batches(batch_id,created_by,quantity,generated,group_id,note) VALUES
        (batch,actor,3,3,role_id,'retire this batch'), (pending,actor,2,1,role_id,'pending'),
        (legacy,actor,1,1,NULL,'expired');
    INSERT INTO invitations(invite_id,token_hash,created_by,created_at,legacy_until,can_download,max_uses,
                            uses,revoked_at,group_id,batch_id,position)
        SELECT code,sha256(uuid_send(code)),actor,now()-interval '2 days',
            CASE WHEN code=legacy THEN now()-interval '1 day' END,false,1,
            (code IN (used,held))::int,CASE WHEN code=revoked THEN now() END,role_id,
            CASE code WHEN held THEN pending WHEN legacy THEN legacy ELSE batch END,pos
        FROM unnest(ids) WITH ORDINALITY AS x(code,pos);
    INSERT INTO account_events(subject,action,details)
        VALUES(reader,'account_joined',jsonb_build_object('invite_id',used));
    ASSERT remove_invitation_records(batch,NULL)=-1;
    ASSERT remove_invitation_records(NULL,ARRAY[active,revoked])=-1;
    ASSERT remove_invitation_records(NULL,ARRAY[held])=-1;
    ASSERT (SELECT count(*) FROM invitations WHERE invite_id=ANY(ids))=5;
    ASSERT remove_invitation_records(NULL,ARRAY[used])=1;
    ASSERT remove_invitation_records(NULL,ARRAY[used])=0;
    ASSERT (SELECT position=3 AND status='active' FROM invite_state WHERE invite_id=active);
    ASSERT (SELECT generated=3 AND cancelled_at IS NULL FROM invite_batches WHERE batch_id=batch);
    UPDATE invitations SET revoked_at=now() WHERE invite_id=active;
    ASSERT remove_invitation_records(batch,NULL)=2;
    ASSERT remove_invitation_records(legacy,NULL)=1;
    ASSERT (SELECT cancelled_at IS NOT NULL AND note='' AND group_id IS NULL FROM invite_batches WHERE batch_id=batch);
    ASSERT EXISTS(SELECT FROM access_group_members WHERE group_id=role_id AND user_id=reader);
    ASSERT EXISTS(SELECT FROM account_events WHERE subject=reader AND action='account_joined');
    ASSERT NOT EXISTS(SELECT FROM invite_state WHERE batch_id IN (batch,legacy));
    ASSERT EXISTS(SELECT FROM invitations WHERE batch_id=pending AND invite_id=held);
END $$;
ROLLBACK;
