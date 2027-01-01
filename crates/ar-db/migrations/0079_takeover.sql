-- Moving over from Plex, Jellyfin, Sonarr and Radarr (docs/takeover.md).

-- What came by the import and is left alone until its takeover. A title stands for all its items, also those to come.
CREATE TABLE hands_off_title (
    title_id INTEGER PRIMARY KEY REFERENCES title(id) ON DELETE CASCADE,
    at       INTEGER NOT NULL
) STRICT;
-- Single items of a title that AlphaReign looks after otherwise.
CREATE TABLE hands_off_item (
    item_id INTEGER PRIMARY KEY REFERENCES item(id) ON DELETE CASCADE,
    at      INTEGER NOT NULL
) STRICT;
-- Libraries the import took files from. What is found there later was put there by the old app too.
CREATE TABLE hands_off_library (
    library_id INTEGER PRIMARY KEY REFERENCES library(id) ON DELETE CASCADE,
    at         INTEGER NOT NULL
) STRICT;
-- The one place that says what is left alone. Asked through ar_db::hands_off.
CREATE VIEW hands_off (item_id, at) AS
    SELECT i.id, h.at FROM hands_off_title h JOIN item i ON i.title_id = h.title_id
    UNION ALL
    SELECT h.item_id, h.at FROM hands_off_item h;

-- When a mark came as history: by the import, of a viewing from before it. It starts nothing. NULL: a mark like every other.
ALTER TABLE watch_state ADD COLUMN history_at INTEGER;

-- What a media server said last about a person and an item: how often it was played, and where they stopped.
CREATE TABLE play_elsewhere (
    user_id   INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    item_id   INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    plays     INTEGER NOT NULL DEFAULT 0,
    played_at INTEGER NOT NULL DEFAULT 0,
    resume_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, item_id)
) STRICT;
CREATE INDEX play_elsewhere_item ON play_elsewhere(item_id);

-- One import: its preview, and what became of it.
CREATE TABLE takeover_run (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER REFERENCES user(id) ON DELETE SET NULL,
    -- previewing, previewed, importing, stopped, done, failed
    state       TEXT NOT NULL,
    -- The apps that are read: {"apps": [ids], "servers": [ids]}
    sources     TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    previewed_at INTEGER,
    finished_at INTEGER,
    step        TEXT,
    error       TEXT
) STRICT;

-- The lines of the plan, in the order they are carried out.
CREATE TABLE takeover_line (
    id      INTEGER PRIMARY KEY,
    run_id  INTEGER NOT NULL REFERENCES takeover_run(id) ON DELETE CASCADE,
    -- library, title, file, mark
    part    TEXT NOT NULL,
    -- take: to be done. here: known already. skip: not taken, with why.
    plan    TEXT NOT NULL,
    label   TEXT NOT NULL,
    why     TEXT,
    -- Which group it is shown under: the library, or the person.
    shown   TEXT NOT NULL DEFAULT '',
    data    TEXT NOT NULL DEFAULT '{}',
    -- done, skipped; NULL while it is open
    result  TEXT,
    note    TEXT
) STRICT;
CREATE INDEX takeover_line_run ON takeover_line(run_id, part, plan, id);
CREATE INDEX takeover_line_open ON takeover_line(run_id, id) WHERE result IS NULL AND plan = 'take';
