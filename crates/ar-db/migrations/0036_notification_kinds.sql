-- More services can be told than the first three, so the list of kinds is no longer fixed in
-- the table. SQLite cannot drop a CHECK rule in place: the table is made again under its name.
CREATE TABLE notification_new (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    kind        TEXT NOT NULL,
    url         TEXT NOT NULL,
    events      TEXT NOT NULL DEFAULT '[]',
    enabled     INTEGER NOT NULL DEFAULT 1,
    last_error  TEXT,
    created_at  INTEGER NOT NULL
) STRICT;
INSERT INTO notification_new SELECT id, name, kind, url, events, enabled, last_error, created_at FROM notification;
DROP TABLE notification;
ALTER TABLE notification_new RENAME TO notification;
