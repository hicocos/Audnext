-- Earlier workers did not distinguish a catalog reference from an installed
-- snapshot. Preserve the existing treatment of legacy rows (NULL).
ALTER TABLE media_contents ADD COLUMN snapshot_installed boolean;
ALTER TABLE media_contents ALTER COLUMN snapshot_installed SET DEFAULT false;
