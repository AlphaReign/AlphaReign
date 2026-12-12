-- Native apps sign in once per device and keep a token (sent as Authorization: Bearer). Only the
-- SHA-256 of a token is stored. A device is listed and revoked on the account page.
CREATE TABLE device (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    token_hash    TEXT NOT NULL UNIQUE,
    created_at    INTEGER NOT NULL,
    last_used_at  INTEGER
) STRICT;
CREATE INDEX device_user ON device(user_id);

-- Sign-in by a code shown on a TV and confirmed by a person signed in elsewhere. The TV asks with
-- its poll token (stored hashed) until the code is confirmed or expires.
CREATE TABLE device_code (
    code        TEXT PRIMARY KEY,
    poll_hash   TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    user_id     INTEGER REFERENCES user(id) ON DELETE CASCADE
) STRICT;
