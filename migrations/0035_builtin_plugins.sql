CREATE TABLE builtin_plugins (
    id text PRIMARY KEY,
    enabled boolean NOT NULL DEFAULT false
);

INSERT INTO builtin_plugins (id) VALUES ('audiobookshelf');

ALTER TABLE devices ADD COLUMN plugin_id text REFERENCES builtin_plugins (id);
CREATE INDEX devices_active_plugin ON devices (plugin_id)
    WHERE plugin_id IS NOT NULL AND revoked_at IS NULL;
