ALTER TABLE item ADD COLUMN good_enough INTEGER NOT NULL DEFAULT 0;
-- When a night last looked for it, so that what was not reached goes first the next time.
ALTER TABLE item ADD COLUMN night_at INTEGER;
-- What a download is to better in the file that is there: dub, words, quality or group. Null: every other download.
ALTER TABLE download ADD COLUMN wish TEXT;
-- Its files that were read to their end, as JSON: the path, and what was wrong with it (empty: nothing).
ALTER TABLE download ADD COLUMN proof TEXT;

-- One nightly search, and what it looked for (docs/nightly-search.md).
CREATE TABLE night_run (
    id          INTEGER PRIMARY KEY,
    day         TEXT NOT NULL,      -- the day it began, by the clock of the machine
    started_at  INTEGER NOT NULL,
    finished_at INTEGER,
    ended       TEXT                -- done, time, limits or indexers
);
CREATE TABLE night_item (
    run_id      INTEGER NOT NULL REFERENCES night_run(id) ON DELETE CASCADE,
    place       INTEGER NOT NULL,
    item_id     INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    why         TEXT NOT NULL,      -- missing, dub, words, quality or group
    state       TEXT NOT NULL,      -- planned, found, nothing or skipped
    detail      TEXT,
    download_id INTEGER REFERENCES download(id) ON DELETE SET NULL,
    at          INTEGER,
    PRIMARY KEY (run_id, item_id)
);
CREATE INDEX night_item_item ON night_item(item_id);
CREATE INDEX night_item_download ON night_item(download_id);
