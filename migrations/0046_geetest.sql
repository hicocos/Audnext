-- Only the API can read the sealed credentials. A fresh install makes no
-- third-party requests until an administrator explicitly enables a scene.
CREATE TABLE geetest_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    enabled boolean NOT NULL DEFAULT false,
    policy jsonb NOT NULL CHECK (jsonb_typeof(policy) = 'object'),
    profiles jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(profiles) = 'object')
);
INSERT INTO geetest_settings(policy) VALUES ('{
    "scenes":{"login":null,"join":null,"registration_code":null,"invite":null,"recover":null,"avatar":null},
    "login_after":0,"invite_after":0,"language":"auto","timeout_ms":10000,
    "hide_success":true,"outside_close":true,"check_ip":false
}');

-- A unique receipt makes concurrent/replayed submissions fail across API instances.
CREATE TABLE geetest_receipts (
    digest bytea PRIMARY KEY CHECK (octet_length(digest)=32),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp()+interval '1 hour',
    upload_hash bytea CHECK (octet_length(upload_hash)=32),
    upload_until timestamptz
);
CREATE INDEX geetest_receipt_expiry ON geetest_receipts(expires_at);
CREATE UNIQUE INDEX geetest_avatar_permit ON geetest_receipts(upload_hash) WHERE upload_hash IS NOT NULL;
