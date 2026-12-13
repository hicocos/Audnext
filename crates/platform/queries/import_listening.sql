-- The caller holds all mapped user locks and the book transaction. Each
-- valid source key is unique in this batch. Preserve any pre-existing state
-- and always record its disposition alongside the newly imported entries.
WITH entries AS MATERIALIZED (
    SELECT * FROM jsonb_to_recordset($4::jsonb) AS e(
        source_user uuid, user_id uuid, kind text, source_key text, source_version uuid,
        source_record_id uuid, target_bookmark uuid, source_updated_ms bigint,
        source_book_ms bigint, listened_ms bigint, result text,
        position jsonb, completed boolean, note text
    )
), progress AS (
    INSERT INTO user_progress (user_id,item_id,revision,position)
    SELECT user_id,$3,1,position FROM entries WHERE kind='progress' AND result='imported'
), completion AS (
    INSERT INTO user_completion (user_id,item_id,revision,completed)
    SELECT user_id,$3,1,completed FROM entries WHERE kind='progress' AND result='imported'
), bookmarks AS (
    INSERT INTO user_bookmarks (bookmark_id,user_id,item_id,position,note)
    SELECT target_bookmark,user_id,$3,position,note FROM entries WHERE kind='bookmark' AND result='imported'
)
INSERT INTO abs_import_listening (
    source_instance,source_user,source_item,kind,source_key,source_version,
    source_record_id,target_bookmark,source_updated_ms,source_book_ms,listened_ms,result
)
SELECT $1,source_user,$2,kind,source_key,source_version,
       source_record_id,target_bookmark,source_updated_ms,source_book_ms,listened_ms,result
FROM entries
