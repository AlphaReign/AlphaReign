-- The night search only looks at first, and replaces a file once a person said "Go" (docs/nightly-search.md).
-- No row: not decided yet, which the first night does. An installation that has files waits for the word.
CREATE TABLE night_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    go INTEGER NOT NULL
);
INSERT INTO night_state (id, go) SELECT 1, 0 WHERE EXISTS (SELECT 1 FROM media_file WHERE deleted_at IS NULL);
-- "Go" was said for this title alone.
ALTER TABLE title ADD COLUMN night_go INTEGER NOT NULL DEFAULT 0;
-- The release that was found for a row whose state is `waits`.
ALTER TABLE night_item ADD COLUMN release TEXT;
