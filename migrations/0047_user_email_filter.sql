-- Existing addresses and delivery preferences are unaffected.
ALTER TABLE smtp_settings ADD COLUMN email_filter jsonb NOT NULL
    DEFAULT '{"enabled":false,"mode":"allowlist","keywords":""}'
    CHECK (jsonb_typeof(email_filter) = 'object'
        AND email_filter ?& ARRAY['enabled','mode','keywords']
        AND jsonb_typeof(email_filter->'enabled') = 'boolean'
        AND email_filter->>'mode' IN ('allowlist','blocklist')
        AND jsonb_typeof(email_filter->'keywords') = 'string'
        AND length(email_filter->>'keywords') <= 4000
        AND (email_filter->>'enabled' = 'false' OR email_filter->>'keywords' <> ''));
