-- An indexer can now be a site AlphaReign searches by itself (nyaa.si is the first), beside the
-- Newznab and Torznab kinds. The rule that named the two kinds goes; the table is made again.
CREATE TABLE indexer_new (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    kind            TEXT NOT NULL,
    url             TEXT NOT NULL,
    api_key         TEXT NOT NULL DEFAULT '',
    categories      TEXT NOT NULL DEFAULT '[]',
    enabled         INTEGER NOT NULL DEFAULT 1,
    priority        INTEGER NOT NULL DEFAULT 25,
    failures        INTEGER NOT NULL DEFAULT 0,
    disabled_until  INTEGER,
    last_error      TEXT,
    created_at      INTEGER NOT NULL
) STRICT;

INSERT INTO indexer_new SELECT id, name, kind, url, api_key, categories, enabled, priority, failures, disabled_until,
                               last_error, created_at FROM indexer;
DROP TABLE indexer;
ALTER TABLE indexer_new RENAME TO indexer;
