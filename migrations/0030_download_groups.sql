-- Earlier booleans did not distinguish an explicit assignment from inherited
-- registration or invitation permissions. All library groups start empty.
UPDATE site_rules SET default_download=false,version=version+1 WHERE default_download;
UPDATE invitations SET can_download=false WHERE can_download;
UPDATE library_grants SET can_download=false WHERE can_download;
DELETE FROM download_leases;

ALTER TABLE site_rules ADD CHECK (NOT default_download);
ALTER TABLE invitations ADD CHECK (NOT can_download);
ALTER TABLE library_grants ADD CHECK (NOT can_download);

CREATE TABLE library_downloaders (
    user_id uuid NOT NULL,
    library_id uuid NOT NULL,
    PRIMARY KEY (user_id, library_id),
    FOREIGN KEY (user_id, library_id) REFERENCES library_grants ON DELETE CASCADE
);

CREATE FUNCTION release_download_group() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    DELETE FROM download_leases d USING media_versions v, catalog_items i
    WHERE d.version_id=v.version_id AND v.item_id=i.item_id
      AND d.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    RETURN NULL;
END $$;
CREATE TRIGGER release_download_group AFTER DELETE ON library_downloaders
FOR EACH ROW EXECUTE FUNCTION release_download_group();

CREATE OR REPLACE FUNCTION release_restricted_library() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='DELETE' OR NOT NEW.can_read OR NOT COALESCE(NEW.can_play,true) THEN
        UPDATE playback_sessions s SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
        FROM catalog_items i WHERE s.item_id=i.item_id AND NOT s.closed
          AND s.user_id=OLD.user_id AND i.library_id=OLD.library_id;
    END IF;
    IF TG_OP='UPDATE' AND NOT NEW.can_read THEN
        DELETE FROM library_downloaders WHERE user_id=OLD.user_id AND library_id=OLD.library_id;
    END IF;
    RETURN NULL;
END $$;
DROP TRIGGER restricted_library ON library_grants;
CREATE TRIGGER restricted_library AFTER UPDATE OF can_read,can_play OR DELETE ON library_grants
FOR EACH ROW EXECUTE FUNCTION release_restricted_library();
