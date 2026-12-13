-- Only a response for the still-current policy can claim a lot. Expire
-- successful receipts in bounded batches, well past the proof lifetime.
WITH expired AS (
    DELETE FROM geetest_receipts WHERE digest IN
        (SELECT digest FROM geetest_receipts WHERE expires_at < statement_timestamp()
         ORDER BY expires_at LIMIT 128)
)
INSERT INTO geetest_receipts(digest,upload_hash,upload_until)
SELECT $1, $3::bytea,
       CASE WHEN $3::bytea IS NOT NULL THEN statement_timestamp()+interval '60 seconds' END
FROM geetest_settings WHERE singleton AND revision=$2
ON CONFLICT DO NOTHING
