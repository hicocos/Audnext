-- Audiobookshelf's scannerParseSubtitle is server-wide. Carry over an
-- existing opt-in only if every library opted in. New or mixed sites use
-- the upstream default. Keep the 0043 values for administrators to inspect.
ALTER TABLE site_rules
    ADD COLUMN scanner_parse_subtitle boolean NOT NULL DEFAULT false;

UPDATE site_rules SET scanner_parse_subtitle=true, version=version+1
WHERE (SELECT bool_and(parse_subtitle) FROM libraries) IS TRUE;

COMMENT ON COLUMN libraries.parse_subtitle IS
    'Historical 0043 setting. Only site_rules.scanner_parse_subtitle is used by scans.';
