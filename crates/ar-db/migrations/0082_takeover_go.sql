-- Moving over, parts 3 and 4 (docs/takeover.md): the Go, which carries out a list, and when it is done.

-- What the old apps said when the list was made, and the rules of AlphaReign then.
ALTER TABLE takeover_list ADD COLUMN apps TEXT;
ALTER TABLE takeover_list ADD COLUMN rules TEXT;
ALTER TABLE takeover_list_file ADD COLUMN item_id INTEGER;

-- A new file that takes the place of another: what is meant, from before the disk is touched until the database has
-- followed. Paths are inside the library. kept: where the old file goes, NULL when it is not kept.
-- brought: NULL for a converted file. An import is done again when it was broken off, so it is always taken back: itself
-- (working is the file of the download, which gets it back) or copy (working is another name or a copy of it).
CREATE TABLE file_switch (
    id           INTEGER PRIMARY KEY,
    library_id   INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    path         TEXT NOT NULL,
    becomes      TEXT NOT NULL,
    working      TEXT NOT NULL,
    kept         TEXT,
    old_size     INTEGER NOT NULL,
    old_modified INTEGER NOT NULL,
    new_size     INTEGER NOT NULL,
    new_modified INTEGER NOT NULL,
    brought      TEXT,
    at           INTEGER NOT NULL
) STRICT;

-- The hidden name under which a file comes into a library, from before it is made until it has its place, or is written
-- down in file_switch. What a kill leaves is removed by it, as long as the file it was made of (source) is there.
-- becomes: the name it gets in the library, where nothing has that name. The line goes with the transaction in which the
-- database learns of the file. Until then it is taken back: removed, or given back to the download as source.
CREATE TABLE file_part (
    id         INTEGER PRIMARY KEY,
    library_id INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    path       TEXT NOT NULL,
    becomes    TEXT,
    source     TEXT NOT NULL,
    size       INTEGER NOT NULL,
    modified   INTEGER NOT NULL,
    at         INTEGER NOT NULL
) STRICT;

-- A subtitle file of a download that goes beside its video, from the moment the database knows the video until it is there.
CREATE TABLE file_beside (
    id         INTEGER PRIMARY KEY,
    library_id INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    path       TEXT NOT NULL,
    source     TEXT NOT NULL,
    -- The download needs it where it lies, too.
    stays      INTEGER NOT NULL
) STRICT;

-- A file that another one under another name has replaced, from the moment the database knows that until it is gone from
-- its place: to the kept files (kept: the name it gets there), or for good.
CREATE TABLE file_old (
    id         INTEGER PRIMARY KEY,
    library_id INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    path       TEXT NOT NULL,
    -- The new one. The old file goes only while that is there.
    new_path   TEXT NOT NULL,
    size       INTEGER NOT NULL,
    modified   INTEGER NOT NULL,
    keeps      INTEGER NOT NULL,
    kept       TEXT,
    at         INTEGER NOT NULL
) STRICT;

-- Every title a list is about, also one without a file.
CREATE TABLE takeover_list_title (
    list_id    INTEGER NOT NULL REFERENCES takeover_list(id) ON DELETE CASCADE,
    title_id   INTEGER NOT NULL,
    library_id INTEGER,
    title      TEXT NOT NULL,
    -- The folders in its library that are its own, as JSON.
    folders    TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (list_id, title_id)
) STRICT, WITHOUT ROWID;

-- What lay in the folders of a title, and where each thing is after the Go. becomes: NULL when it stays.
CREATE TABLE takeover_list_entry (
    id       INTEGER PRIMARY KEY,
    list_id  INTEGER NOT NULL REFERENCES takeover_list(id) ON DELETE CASCADE,
    title_id INTEGER NOT NULL,
    path     TEXT NOT NULL,
    becomes  TEXT,
    size     INTEGER NOT NULL,
    -- In nanoseconds.
    modified INTEGER NOT NULL,
    video    INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS takeover_list_entry_title ON takeover_list_entry(list_id, title_id, id);

-- The single steps on the disk, in their order.
CREATE TABLE takeover_list_step (
    id       INTEGER PRIMARY KEY,
    list_id  INTEGER NOT NULL REFERENCES takeover_list(id) ON DELETE CASCADE,
    title_id INTEGER NOT NULL,
    -- folder, file
    kind     TEXT NOT NULL,
    path     TEXT NOT NULL,
    becomes  TEXT NOT NULL,
    -- It goes to another disk.
    copies   INTEGER NOT NULL DEFAULT 0,
    size     INTEGER NOT NULL DEFAULT 0,
    modified INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX takeover_list_step_title ON takeover_list_step(list_id, title_id, id);

-- What an old app said last, and what it looked out for before somebody told it to stop.
CREATE TABLE takeover_app (
    source_id INTEGER PRIMARY KEY REFERENCES import_source(id) ON DELETE CASCADE,
    at        INTEGER NOT NULL,
    said      TEXT NOT NULL
) STRICT;

-- One Go: a list, for all of it, a library or a title.
CREATE TABLE takeover_go (
    id          INTEGER PRIMARY KEY,
    list_id     INTEGER NOT NULL REFERENCES takeover_list(id),
    user_id     INTEGER REFERENCES user(id) ON DELETE SET NULL,
    -- What it is for, in words: a library, a title, or NULL for everything.
    only_for    TEXT,
    -- Old apps the person said are switched off, as JSON.
    off         TEXT NOT NULL DEFAULT '[]',
    -- going, paused, stopped, done
    state       TEXT NOT NULL,
    step        TEXT,
    why         TEXT,
    created_at  INTEGER NOT NULL,
    finished_at INTEGER
) STRICT;

CREATE TABLE takeover_go_title (
    id         INTEGER PRIMARY KEY,
    go_id      INTEGER NOT NULL REFERENCES takeover_go(id) ON DELETE CASCADE,
    title_id   INTEGER NOT NULL,
    library_id INTEGER,
    title      TEXT NOT NULL,
    -- waits, moving, moved, free, done; held; backing (an error: taken back, then held); undoing, undone; left (the Go was stopped)
    state      TEXT NOT NULL,
    why        TEXT,
    -- What Undo gives back, as JSON.
    before     TEXT,
    -- The request the Go made.
    request_id INTEGER,
    changed_at INTEGER NOT NULL,
    UNIQUE (go_id, title_id)
) STRICT;
CREATE INDEX takeover_go_title_state ON takeover_go_title(state, id);
CREATE INDEX takeover_go_title_title ON takeover_go_title(title_id, id);

CREATE TABLE takeover_go_step (
    id          INTEGER PRIMARY KEY,
    go_title_id INTEGER NOT NULL REFERENCES takeover_go_title(id) ON DELETE CASCADE,
    library_id  INTEGER NOT NULL,
    kind        TEXT NOT NULL,
    path        TEXT NOT NULL,
    becomes     TEXT NOT NULL,
    copies      INTEGER NOT NULL DEFAULT 0,
    size        INTEGER NOT NULL DEFAULT 0,
    modified    INTEGER NOT NULL DEFAULT 0,
    -- open: the database has the old path. copied: a copy on the other disk gets its name. named: the database has the
    -- new path, and the old file may still be there. done. undone.
    state       TEXT NOT NULL DEFAULT 'open'
) STRICT;
CREATE INDEX takeover_go_step_title ON takeover_go_step(go_title_id, id);

-- When it was said that the old apps are not needed any more, with the report. One row for each time.
CREATE TABLE takeover_done (
    id      INTEGER PRIMARY KEY,
    at      INTEGER NOT NULL,
    report  TEXT NOT NULL,
    -- People were told.
    told    INTEGER NOT NULL DEFAULT 0
) STRICT;
-- What the import could not bring in, and may stay as it is: somebody has seen it and said so.
CREATE TABLE takeover_may_stay (
    what TEXT PRIMARY KEY,
    at   INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
-- Whose watch marks an import read: [[server, person]], as JSON. NULL: an import from before this was written down.
ALTER TABLE takeover_run ADD COLUMN people TEXT;
