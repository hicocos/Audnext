-- Exercise snapshot precedence, sharing, and recovery on the live view.
BEGIN;
SET LOCAL plpgsql.check_asserts = on;
DO $$
DECLARE
    library uuid;
    book uuid;
    first_version uuid;
    second_version uuid;
    empty_version uuid;
    good bytea := sha256(uuid_send(gen_random_uuid()));
    pending bytea := sha256(uuid_send(gen_random_uuid()));
    legacy bytea := sha256(uuid_send(gen_random_uuid()));
BEGIN
    INSERT INTO libraries(name) VALUES ('Snapshot test') RETURNING library_id INTO library;
    INSERT INTO catalog_items(library_id,title,title_key,search_fields,metadata,availability)
        VALUES(library,'Snapshot','snapshot','{snapshot}','{}','available') RETURNING item_id INTO book;
    INSERT INTO media_versions(item_id,signature,duration_ms) VALUES(book,good,3) RETURNING version_id INTO first_version;
    INSERT INTO media_versions(item_id,signature,duration_ms) VALUES(book,pending,2) RETURNING version_id INTO second_version;
    INSERT INTO media_versions(item_id,signature,duration_ms) VALUES(book,legacy,1) RETURNING version_id INTO empty_version;

    INSERT INTO media_contents(sha256,size_bytes,snapshot_installed) VALUES
        (good,100,true), (good,101,true), (pending,100,false), (legacy,100,NULL);
    INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,stream_index,sha256,size_bytes) VALUES
        (first_version,1,0,1,0,good,100), (first_version,2,1,1,0,pending,100), (first_version,3,2,1,0,legacy,100),
        (second_version,1,0,1,0,good,100), (second_version,2,1,1,0,good,100);

    ASSERT (SELECT state='installed' FROM media_version_snapshot_states WHERE version_id=empty_version);
    ASSERT (SELECT state='uninstalled' FROM media_version_snapshot_states WHERE version_id=first_version);
    ASSERT (SELECT state='installed' FROM media_version_snapshot_states WHERE version_id=second_version);
    INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence) VALUES
        (second_version,good,101,'MEDIA_GONE','invalid_snapshot');
    ASSERT (SELECT state='installed' FROM media_version_snapshot_states WHERE version_id=second_version);
    INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence) VALUES
        (second_version,good,100,'MEDIA_GONE','verified_installation'),
        (first_version,good,100,'MEDIA_GONE','verified_installation');
    ASSERT (SELECT count(*)=2 FROM media_version_snapshot_states
            WHERE version_id IN (first_version,second_version) AND state='faulted');
    DELETE FROM version_snapshot_faults WHERE version_id=first_version;
    ASSERT (SELECT state='faulted' FROM media_version_snapshot_states WHERE version_id=first_version);
    DELETE FROM version_snapshot_faults WHERE version_id=second_version;
    ASSERT (SELECT state='uninstalled' FROM media_version_snapshot_states WHERE version_id=first_version);
    UPDATE media_contents SET snapshot_installed=true WHERE sha256=pending;
    ASSERT (SELECT state='unknown' FROM media_version_snapshot_states WHERE version_id=first_version);
    UPDATE media_contents SET snapshot_installed=true WHERE sha256=legacy;
    ASSERT (SELECT state='installed' FROM media_version_snapshot_states WHERE version_id=first_version);
END $$;
ROLLBACK;
