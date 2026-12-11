CREATE TABLE smtp_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    enabled boolean NOT NULL DEFAULT false,
    from_address text NOT NULL DEFAULT '' CHECK (octet_length(from_address) <= 254),
    host text NOT NULL DEFAULT '' CHECK (octet_length(host) <= 253),
    port integer NOT NULL DEFAULT 465 CHECK (port BETWEEN 1 AND 65535),
    security text NOT NULL DEFAULT 'tls' CHECK (security IN ('tls', 'starttls')),
    auth boolean NOT NULL DEFAULT true,
    username text NOT NULL DEFAULT '' CHECK (octet_length(username) <= 512),
    password_ciphertext bytea CHECK (octet_length(password_ciphertext) BETWEEN 29 AND 1052),
    test_after timestamptz NOT NULL DEFAULT '-infinity',
    CHECK (NOT enabled OR (from_address <> '' AND host <> '' AND (NOT auth OR password_ciphertext IS NOT NULL)))
);

INSERT INTO smtp_settings DEFAULT VALUES;
