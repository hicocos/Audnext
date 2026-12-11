-- An immutable content digest stays valid across repair, but earlier
-- clients may have cached damaged bytes under that digest's HTTP validator.
ALTER TABLE media_contents ADD COLUMN snapshot_cache_key uuid;
