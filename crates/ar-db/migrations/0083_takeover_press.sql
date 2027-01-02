-- What a press on Go or on going on was answered, by the id the app gave it. The same id gives the same answer again and
-- begins nothing: an app whose connection broke can ask once more.
CREATE TABLE takeover_press (
    id     TEXT PRIMARY KEY,
    -- What was pressed: an id is not used again for something else.
    what   TEXT NOT NULL,
    -- The answer, as JSON.
    answer TEXT NOT NULL,
    at     INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
-- The old apps a Go waits for because they do not answer, as JSON. It holds as long as `why` does.
ALTER TABLE takeover_go ADD COLUMN waits_for TEXT;
