-- A targeted scan can repair a source whose media revision changes during the scan.
-- Keep the revision it was asked to repair. Historical jobs have no such snapshot.
ALTER TABLE scan_jobs ADD COLUMN target_version_id uuid
    CHECK (target_version_id IS NULL OR target_item_id IS NOT NULL);

ALTER TABLE scan_runs ADD COLUMN walked_entries integer NOT NULL DEFAULT 0 CHECK (walked_entries >= 0),
    ADD COLUMN inventory_slices integer NOT NULL DEFAULT 0 CHECK (inventory_slices >= 0);
