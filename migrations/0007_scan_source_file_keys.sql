-- Physical membership of the current location, independent of track order.
ALTER TABLE scan_locations ADD COLUMN source_file_keys jsonb
    CHECK (jsonb_typeof(source_file_keys) = 'array'
           AND source_file_keys <> '[]'::jsonb);
