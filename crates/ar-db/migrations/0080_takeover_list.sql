-- Moving over, part 2 (docs/takeover.md): the list of what AlphaReign will do with the files. Only to look at.
CREATE TABLE takeover_list (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER REFERENCES user(id) ON DELETE SET NULL,
    -- making, ready, failed
    state       TEXT NOT NULL,
    -- What was chosen, by the key of a rule: {"names": "ours"}. What is not in it is as it is beforehand.
    choices     TEXT NOT NULL DEFAULT '{}',
    created_at  INTEGER NOT NULL,
    finished_at INTEGER,
    step        TEXT,
    error       TEXT,
    -- The rules side by side, the warnings and the numbers.
    summary     TEXT
) STRICT;

-- What becomes of each file. One that is renamed and looked for better has a line for each.
CREATE TABLE takeover_list_file (
    id       INTEGER PRIMARY KEY,
    list_id  INTEGER NOT NULL REFERENCES takeover_list(id) ON DELETE CASCADE,
    library  TEXT NOT NULL,
    title_id INTEGER NOT NULL,
    title    TEXT NOT NULL,
    -- None for what is fetched: it is not there yet.
    media_file_id INTEGER,
    label    TEXT NOT NULL,
    -- stays, renamed, moved, converted, better, fetched, deleted
    what     TEXT NOT NULL,
    -- The key of the rule that causes it, and what it says.
    rule     TEXT NOT NULL,
    why      TEXT NOT NULL,
    path     TEXT,
    becomes  TEXT,
    bytes    INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX takeover_list_file_title ON takeover_list_file(list_id, title_id, id);
CREATE INDEX takeover_list_file_what ON takeover_list_file(list_id, what, title_id);

-- Which file of a library has a path: asked for each file by what looks at whole libraries.
CREATE INDEX IF NOT EXISTS media_file_path ON media_file(library_id, path) WHERE deleted_at IS NULL;
