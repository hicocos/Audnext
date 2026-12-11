CREATE TABLE plugin_packages (
    id text PRIMARY KEY CHECK (id COLLATE "C" ~ '^[a-z][a-z0-9]*(-[a-z0-9]+)*$'
        AND char_length(id) BETWEEN 3 AND 64 AND id <> 'audiobookshelf'),
    manifest jsonb NOT NULL CHECK (jsonb_typeof(manifest) = 'object'
        AND manifest->>'id' IS NOT DISTINCT FROM id
        AND manifest->'schema_version' IS NOT DISTINCT FROM '1'::jsonb
        AND octet_length(manifest::text) <= 32768),
    digest text NOT NULL CHECK (digest COLLATE "C" ~ '^[0-9a-f]{64}$'),
    revision uuid NOT NULL,
    enabled boolean NOT NULL DEFAULT false,
    installed_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
