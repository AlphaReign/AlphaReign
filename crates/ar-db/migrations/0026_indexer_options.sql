-- What an admin can set per indexer. NULL means no limit, or the setting for all torrents.
ALTER TABLE indexer ADD COLUMN daily_limit INTEGER;
ALTER TABLE indexer ADD COLUMN min_seeders INTEGER;
ALTER TABLE indexer ADD COLUMN seed_ratio_percent INTEGER;
ALTER TABLE indexer ADD COLUMN seed_hours INTEGER;

-- Each time an indexer was asked: for the daily limit, and to show how an indexer is doing.
CREATE TABLE indexer_query (
    id          INTEGER PRIMARY KEY,
    indexer_id  INTEGER NOT NULL REFERENCES indexer(id) ON DELETE CASCADE,
    at          INTEGER NOT NULL,
    calls       INTEGER NOT NULL,
    ok          INTEGER NOT NULL,
    found       INTEGER NOT NULL DEFAULT 0,
    ms          INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX indexer_query_at ON indexer_query(indexer_id, at);
