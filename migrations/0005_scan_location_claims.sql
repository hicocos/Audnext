-- A displaced missing location retains its actual path and item history.
ALTER TABLE scan_locations
    ADD COLUMN path_claimed boolean NOT NULL DEFAULT true,
    ADD CONSTRAINT scan_locations_unclaimed_missing CHECK (path_claimed OR state = 'missing'),
    DROP CONSTRAINT scan_locations_root_id_relative_path_key;

CREATE UNIQUE INDEX scan_locations_claimed_path ON scan_locations (root_id, relative_path)
    WHERE path_claimed;
