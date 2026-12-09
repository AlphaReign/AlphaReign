-- Where AlphaReign tells people what happened: a Discord channel, an ntfy topic, or any address
-- that takes a JSON message. `events` is a JSON list of history kinds; empty means all.
CREATE TABLE notification (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    kind        TEXT NOT NULL CHECK (kind IN ('discord', 'ntfy', 'webhook')),
    url         TEXT NOT NULL,
    events      TEXT NOT NULL DEFAULT '[]',
    enabled     INTEGER NOT NULL DEFAULT 1,
    last_error  TEXT,
    created_at  INTEGER NOT NULL
) STRICT;
