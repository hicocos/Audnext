CREATE TABLE users (
    user_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    username text NOT NULL UNIQUE CHECK (char_length(username) BETWEEN 1 AND 128),
    password_hash text NOT NULL CHECK (password_hash LIKE '$argon2id$%'),
    is_operator boolean NOT NULL DEFAULT false
);

CREATE TABLE devices (
    device_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 128),
    created_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz CHECK (revoked_at >= created_at)
);
CREATE INDEX devices_user_page ON devices (user_id, device_id);

CREATE TABLE libraries (
    library_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 256)
);

CREATE TABLE library_grants (
    user_id uuid NOT NULL REFERENCES users,
    library_id uuid NOT NULL REFERENCES libraries,
    can_read boolean NOT NULL DEFAULT false,
    can_download boolean NOT NULL DEFAULT false,
    can_manage boolean NOT NULL DEFAULT false,
    PRIMARY KEY (user_id, library_id)
);
CREATE INDEX library_grants_library ON library_grants (library_id);
