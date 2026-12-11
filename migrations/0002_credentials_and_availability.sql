ALTER TABLE libraries ADD COLUMN availability text NOT NULL DEFAULT 'unknown'
    CHECK (availability IN ('online', 'degraded', 'offline', 'unknown'));

CREATE TYPE credential_transport AS ENUM ('web', 'bearer');

CREATE TABLE credential_families (
    family_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    device_id uuid NOT NULL REFERENCES devices,
    transport credential_transport NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz CHECK (revoked_at >= created_at),
    CHECK (expires_at > created_at AND expires_at <= created_at + interval '30 days')
);
CREATE INDEX credential_families_device ON credential_families (device_id, family_id);
CREATE INDEX credential_families_expiry ON credential_families (expires_at);

CREATE TABLE credentials (
    access_hash bytea PRIMARY KEY CHECK (octet_length(access_hash) = 32),
    refresh_hash bytea NOT NULL UNIQUE CHECK (octet_length(refresh_hash) = 32),
    family_id uuid NOT NULL REFERENCES credential_families ON DELETE CASCADE,
    issued_at timestamptz NOT NULL DEFAULT now(),
    access_expires_at timestamptz NOT NULL CHECK (access_expires_at > issued_at),
    consumed_at timestamptz CHECK (consumed_at >= issued_at)
);
CREATE UNIQUE INDEX credentials_current_family ON credentials (family_id) WHERE consumed_at IS NULL;
