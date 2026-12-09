-- A Plex server and a Jellyfin server may have the same name; two of one kind may not.
-- SQLite cannot drop a UNIQUE rule in place, so the table is made again under its old
-- name. Foreign-key checks are off while migrations run, so the tables that refer to
-- media_server keep their rows and refer to the new table afterwards.
CREATE TABLE media_server_new (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('plex', 'jellyfin')),
    name        TEXT NOT NULL COLLATE NOCASE,
    url         TEXT NOT NULL,
    token       TEXT NOT NULL,
    enabled     INTEGER NOT NULL DEFAULT 1,
    last_error  TEXT,
    created_at  INTEGER NOT NULL,
    UNIQUE (kind, name)
) STRICT;

INSERT INTO media_server_new (id, kind, name, url, token, enabled, last_error, created_at)
SELECT id, kind, name, url, token, enabled, last_error, created_at FROM media_server;

DROP TABLE media_server;

ALTER TABLE media_server_new RENAME TO media_server;
