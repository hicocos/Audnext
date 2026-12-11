CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;
CREATE COLLATION discovery_characters (provider = icu, locale = 'und', deterministic = true);

-- Existing case-folded fields remain the source of the legacy literal query.
CREATE FUNCTION discovery_text(input text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT btrim(regexp_replace(normalize(input, NFKC) COLLATE discovery_characters, '[^[:alnum:]]+', ' ', 'g'))
$$;

CREATE FUNCTION discovery_document(fields text[]) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT string_agg(discovery_text(field), E'\n' ORDER BY ord)
    FROM unnest(fields) WITH ORDINALITY AS f(field, ord)
$$;

CREATE FUNCTION discovery_short_terms(document text) RETURNS text[]
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT ARRAY(
        SELECT DISTINCT substr(word, at, size) COLLATE "C"
        FROM regexp_split_to_table(document, '[[:space:]]+') AS word
        CROSS JOIN LATERAL generate_series(1, char_length(word)) AS at
        CROSS JOIN generate_series(1, 2) AS size
        WHERE at + size - 1 <= char_length(word)
        ORDER BY 1
    )
$$;

CREATE FUNCTION discovery_title(input text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog, public AS $$
    SELECT coalesce(string_agg(
        CASE WHEN part[1] IS NULL THEN part[2]
             ELSE '0' || lpad(length(number)::text, 3, '0') || number END, '' ORDER BY ord), '')
    FROM regexp_matches(left(discovery_text(input),512), '([0-9]+)|([^0-9]+)', 'g')
        WITH ORDINALITY AS parts(part, ord)
    CROSS JOIN LATERAL (VALUES (coalesce(nullif(ltrim(part[1], '0'), ''), '0'))) AS digits(number)
$$;

ALTER TABLE catalog_items
    ADD COLUMN discovery_document text COLLATE "C"
        GENERATED ALWAYS AS (discovery_document(search_fields)) STORED,
    ADD COLUMN discovery_title text COLLATE "C"
        GENERATED ALWAYS AS (discovery_title(title_key)) STORED,
    ADD COLUMN work_id uuid NOT NULL DEFAULT gen_random_uuid();
CREATE INDEX catalog_discovery_terms ON catalog_items USING gin (discovery_short_terms(discovery_document))
    WHERE NOT hidden;
CREATE INDEX catalog_discovery_text ON catalog_items USING gin (discovery_document gin_trgm_ops)
    WHERE NOT hidden;
CREATE INDEX catalog_discovery_order ON catalog_items (discovery_title,item_id) WHERE NOT hidden;
CREATE INDEX catalog_discovery_library ON catalog_items (library_id,discovery_title,item_id) WHERE NOT hidden;
CREATE INDEX catalog_work ON catalog_items (work_id) WHERE NOT hidden;

ALTER TABLE item_entities ADD COLUMN volume integer CHECK (volume BETWEEN 1 AND 1000000);
CREATE INDEX catalog_series_volume ON item_entities (entity_id,volume,item_id) WHERE volume IS NOT NULL;

ALTER TABLE user_progress ADD COLUMN last_confirmed_at timestamptz;
UPDATE user_progress p SET last_confirmed_at = (
    SELECT max(committed_at) FROM playback_events e
    WHERE e.user_id=p.user_id AND e.item_id=p.item_id AND e.entry IS NOT NULL
) WHERE p.position IS NOT NULL;
CREATE INDEX user_progress_recent ON user_progress (user_id,last_confirmed_at DESC NULLS LAST,item_id)
    WHERE position IS NOT NULL;

CREATE FUNCTION stamp_confirmed_progress() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    NEW.last_confirmed_at = statement_timestamp();
    RETURN NEW;
END $$;
CREATE TRIGGER progress_confirmation BEFORE INSERT OR UPDATE OF position ON user_progress
FOR EACH ROW WHEN (NEW.position IS NOT NULL) EXECUTE FUNCTION stamp_confirmed_progress();

CREATE TABLE user_collections (
    user_id uuid NOT NULL REFERENCES users,
    collection_id uuid NOT NULL,
    name text CHECK (char_length(btrim(name)) BETWEEN 1 AND 100),
    item_ids uuid[] NOT NULL CHECK (cardinality(item_ids) <= 100),
    revision bigint NOT NULL CHECK (revision BETWEEN 1 AND 9007199254740991),
    CHECK ((collection_id='00000000-0000-0000-0000-000000000000') = (name IS NULL)),
    PRIMARY KEY (user_id,collection_id)
);

CREATE FUNCTION erase_user_collections() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM user_collections WHERE user_id = NEW.user_id;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION erase_user_collections() FROM PUBLIC;
CREATE TRIGGER account_collections_erasure AFTER UPDATE OF erased_at ON users
FOR EACH ROW WHEN (NEW.erased_at IS NOT NULL AND OLD.erased_at IS NULL)
EXECUTE FUNCTION erase_user_collections();
