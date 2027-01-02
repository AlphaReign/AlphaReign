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
-- A torrent nobody seeds rests at every indexer: by its info hash, or by its name in small letters and digits where the hash of
-- one of the two is not known. Only entries for that reason have them.
ALTER TABLE blocklist ADD COLUMN torrent_key TEXT;
ALTER TABLE blocklist ADD COLUMN info_hash TEXT;
-- Several files and folders that change their names together: a rename, a put-back by hand, a title that goes to another
-- library, an album. Written down before the first name changes, until the last is done. As long as known is 0 the
-- database has the old names, and a stop takes all of it back; the transaction that tells it the new ones sets it, and
-- from then on only what is left over is cleared away.
CREATE TABLE file_move (
    id     INTEGER PRIMARY KEY,
    known  INTEGER NOT NULL DEFAULT 0,
    -- The folders that are empty then go too.
    tidies INTEGER NOT NULL DEFAULT 0,
    at     INTEGER NOT NULL
) STRICT;
CREATE TABLE file_move_step (
    id           INTEGER PRIMARY KEY,
    move_id      INTEGER NOT NULL REFERENCES file_move(id) ON DELETE CASCADE,
    -- NULL: path is a whole one, of a file of a download. Else it is inside the library, as becomes is in library_id.
    from_library INTEGER REFERENCES library(id) ON DELETE CASCADE,
    path         TEXT NOT NULL,
    library_id   INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    becomes      TEXT NOT NULL,
    folder       INTEGER NOT NULL DEFAULT 0,
    -- Of the file at path, and of its copy, which can have other tags. 0 for a folder.
    size         INTEGER NOT NULL DEFAULT 0,
    modified     INTEGER NOT NULL DEFAULT 0,
    new_size     INTEGER,
    new_modified INTEGER,
    -- open. copied: what has the new name is a copy, or a second name. freed: and the old one is gone, as the next file
    -- needs its name.
    state        TEXT NOT NULL DEFAULT 'open',
    -- The file is needed at path, too.
    stays        INTEGER NOT NULL DEFAULT 0,
    -- At its new name it only waits until the others are known, and goes then: a track that a new one replaces.
    drops        INTEGER NOT NULL DEFAULT 0,
    -- How many folders above becomes were not there.
    made         INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX file_move_step_move ON file_move_step(move_id, id);
