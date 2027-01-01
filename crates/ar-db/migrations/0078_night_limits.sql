-- How often in a row the night found nothing better for the file of an item: it then waits 7, 14 or 30 nights.
ALTER TABLE item ADD COLUMN better_misses INTEGER NOT NULL DEFAULT 0;
-- When the indexer last said that its limit is reached: a night leaves it alone after that.
ALTER TABLE indexer ADD COLUMN limit_at INTEGER;

-- The episodes one search for their season served at an indexer, and when (docs/nightly-search.md).
CREATE TABLE season_served (
    item_id    INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    indexer_id INTEGER NOT NULL REFERENCES indexer(id) ON DELETE CASCADE,
    at         INTEGER NOT NULL,
    whole      INTEGER NOT NULL,    -- 1: the answer was whole, so the episode needs no search of its own there
    PRIMARY KEY (item_id, indexer_id)
);
CREATE INDEX season_served_indexer ON season_served(indexer_id);
