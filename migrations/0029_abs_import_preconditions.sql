-- Persist the current ordered paths independently of the content version.
-- The latest compatible v28 observation seeds the pointer. Future updates
-- record it with the item's source state, independent of wall-clock order.
ALTER TABLE abs_import_items
    ADD COLUMN last_track_paths jsonb
        CHECK (jsonb_typeof(last_track_paths) = 'array'),
    ADD COLUMN metadata_revision bigint NOT NULL DEFAULT 1
        CHECK (metadata_revision > 0);

UPDATE abs_import_items i
SET last_track_paths = (
    SELECT l.track_paths
    FROM abs_import_locations l JOIN abs_import_batches b USING(batch_id)
    WHERE (l.source_instance,l.source_item,l.source_folder,l.source_path,l.source_version)
        = (i.source_instance,i.source_item,i.last_folder,i.last_source_path,i.last_fingerprint)
    ORDER BY b.started_at DESC,l.batch_id DESC
    LIMIT 1
);

ALTER TABLE abs_import_listening
    ADD COLUMN corrected_from_ms bigint
        CHECK (corrected_from_ms IS NULL OR
              (kind='bookmark' AND result='imported' AND corrected_from_ms>=0
               AND source_book_ms IS NOT NULL AND corrected_from_ms<>source_book_ms));

CREATE INDEX abs_import_bookmark_receipt
    ON abs_import_listening(target_bookmark) WHERE target_bookmark IS NOT NULL;
