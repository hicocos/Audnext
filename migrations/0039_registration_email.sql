ALTER TABLE smtp_settings ADD COLUMN registration_email_required boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT registration_email_required OR enabled);
ALTER TABLE mail_templates DROP CONSTRAINT mail_templates_kind_check,
    ADD CHECK (kind IN ('signup', 'verify', 'welcome', 'renewed', 'expiring', 'expired', 'grace_ending', 'feedback', 'test'));
ALTER TABLE auth_budgets DROP CONSTRAINT auth_budgets_lane_check,
    ADD CHECK (lane IN ('login','join','recover','enroll','invite','signup_email'));

-- No account exists until registration commits. Keep only a rate-limit key
-- and a keyed verifier, never a submitted address or a deliverable code.
CREATE TABLE registration_codes (
    address_key bytea PRIMARY KEY CHECK (octet_length(address_key)=32),
    challenge_id uuid NOT NULL,
    code_hash bytea NOT NULL CHECK (octet_length(code_hash)=32),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 5),
    resend_at timestamptz NOT NULL,
    valid_until timestamptz NOT NULL
);
CREATE INDEX registration_codes_cleanup ON registration_codes(valid_until);

-- Keep a selective lookup for old and new names in a single login query.
CREATE INDEX users_name_lookup ON users (username COLLATE library_name_order);
