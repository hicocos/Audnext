CREATE COLLATION library_name_order (
    provider = icu,
    locale = 'und-u-ks-level2',
    deterministic = false
);

CREATE INDEX libraries_name_page ON libraries (
    (normalize(name, NFC)) COLLATE library_name_order, library_id
);
CREATE INDEX devices_user_created_page ON devices (user_id, created_at, device_id);
DROP INDEX devices_user_page;
