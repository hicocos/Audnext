-- A built-in reader group is identified by its flag, never by a user-editable
-- name. Do not silently adopt an existing group or expand old library grants.
ALTER TABLE access_groups ADD COLUMN is_default boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT default_group_active CHECK (NOT is_default OR retired_at IS NULL);
CREATE UNIQUE INDEX one_default_access_group ON access_groups (is_default) WHERE is_default;

DO $$
DECLARE
    title text := '默认角色组';
    suffix integer := 0;
BEGIN
    WHILE EXISTS (SELECT FROM access_groups WHERE retired_at IS NULL AND lower(name) = lower(title)) LOOP
        suffix := suffix + 1;
        title := '默认角色组（系统' || suffix || '）';
    END LOOP;
    INSERT INTO access_groups (name, is_default) VALUES (title, true);
END $$;

-- An explicitly configured grant for open registration follows the new
-- default role. The group starts with no members, so existing users keep
-- their previous effective permissions.
INSERT INTO access_group_rights
    (group_id, library_id, can_read, can_play, can_download, can_edit, can_manage, can_publish)
SELECT group_id, default_library, true, true, false, false, false, false
FROM access_groups CROSS JOIN site_rules WHERE is_default AND default_library IS NOT NULL;

ALTER TABLE site_rules ADD COLUMN default_group_id uuid REFERENCES access_groups;
UPDATE site_rules SET default_group_id = (SELECT group_id FROM access_groups WHERE is_default), version = version + 1;
ALTER TABLE site_rules ALTER COLUMN default_group_id SET NOT NULL,
    DROP COLUMN default_download, DROP COLUMN default_library;
