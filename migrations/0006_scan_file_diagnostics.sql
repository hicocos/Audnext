-- A deferred or rejected source can have a scan result before it has a book identity.
ALTER TABLE scan_runs ADD COLUMN file_diagnostics jsonb NOT NULL DEFAULT '{}'
    CHECK (jsonb_typeof(file_diagnostics) = 'object');
