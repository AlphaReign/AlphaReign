-- Titles a person saved for later. Nothing is downloaded for them; they need not be in the catalogue.
CREATE TABLE watchlist (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('movie', 'series', 'anime')),
    tmdb_id      INTEGER NOT NULL,
    name         TEXT NOT NULL,
    year         INTEGER,
    poster_path  TEXT,
    added_at     INTEGER NOT NULL,
    UNIQUE (user_id, kind, tmdb_id)
) STRICT;
