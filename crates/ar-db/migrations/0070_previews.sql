-- Small pictures of a film for the bar while seeking (ar-stream, previews): one row for each file that was
-- looked at, the pictures themselves in <data>/previews. Gone with the file; made anew when it is another one.
CREATE TABLE preview (
    media_file_id INTEGER PRIMARY KEY REFERENCES media_file(id) ON DELETE CASCADE,
    size_bytes    INTEGER NOT NULL,             -- of the film they were made from
    modified_at   INTEGER NOT NULL,
    state         TEXT NOT NULL CHECK (state IN ('done', 'failed')),
    interval      REAL NOT NULL DEFAULT 0,      -- seconds between two pictures
    count         INTEGER NOT NULL DEFAULT 0,
    width         INTEGER NOT NULL DEFAULT 0,
    height        INTEGER NOT NULL DEFAULT 0,
    bytes         INTEGER NOT NULL DEFAULT 0,
    source        TEXT,                         -- index, whole, bif or trickplay
    error         TEXT,
    made_at       INTEGER NOT NULL
) STRICT;

ALTER TABLE library ADD COLUMN previews INTEGER NOT NULL DEFAULT 1;
