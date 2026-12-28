-- Conversion profiles, which libraries and titles use them, and the versions they made: files kept
-- beside the original, which is never changed.

CREATE TABLE conversion_profile (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    built_in    INTEGER NOT NULL DEFAULT 0,
    settings    TEXT NOT NULL,              -- JSON (ar_stream::conversion::Settings)
    -- After its first five versions of existing files it waits until somebody looked at them.
    go_on       INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL
) STRICT;

INSERT INTO conversion_profile (name, built_in, settings, created_at) VALUES
    ('For iPhone, iPad and Mac', 1,
     '{"copyPicture":true,"maxHeight":1080,"maxMbps":10,"quality":21,"onlySmaller":false,"surround":true,"atmosFirst":true}',
     CAST(strftime('%s', 'now') AS INTEGER)),
    ('Smaller library', 1,
     '{"copyPicture":false,"maxHeight":1080,"maxMbps":0,"quality":18,"onlySmaller":true,"surround":true,"atmosFirst":true}',
     CAST(strftime('%s', 'now') AS INTEGER));

-- New files, those added after `since`, get their versions by themselves.
CREATE TABLE library_conversion (
    library_id  INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    profile_id  INTEGER NOT NULL REFERENCES conversion_profile(id) ON DELETE CASCADE,
    since       INTEGER NOT NULL,
    PRIMARY KEY (library_id, profile_id)
) STRICT, WITHOUT ROWID;

-- A title chooses for itself when own_conversion is 1: the profiles listed for it, or none.
ALTER TABLE title ADD COLUMN own_conversion INTEGER NOT NULL DEFAULT 0;
CREATE TABLE title_conversion (
    title_id    INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    profile_id  INTEGER NOT NULL REFERENCES conversion_profile(id) ON DELETE CASCADE,
    since       INTEGER NOT NULL,
    PRIMARY KEY (title_id, profile_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE media_version (
    id             INTEGER PRIMARY KEY,
    -- No references: the row must outlive its film until its files are removed too.
    media_file_id  INTEGER NOT NULL,
    item_id        INTEGER NOT NULL,
    library_id     INTEGER NOT NULL,        -- the library whose folder holds it
    profile_id     INTEGER REFERENCES conversion_profile(id) ON DELETE SET NULL,
    name           TEXT NOT NULL,           -- of the profile when it was made
    -- waiting, making, ready, left (left alone, see reason) or failed
    state          TEXT NOT NULL CHECK (state IN ('waiting', 'making', 'ready', 'left', 'failed')),
    existing       INTEGER NOT NULL DEFAULT 0, -- made for a file that was there before the profile
    reason         TEXT,                    -- why it was left alone or failed, in words
    folder         TEXT,                    -- relative to the library folder
    source_bytes   INTEGER,                 -- the original it was made from; another size: it is out of date
    size_bytes     INTEGER,
    modified_at    INTEGER,
    facts          TEXT,
    keyframes      BLOB,
    copied         INTEGER NOT NULL DEFAULT 0, -- the picture is the original's, without loss
    source_height  INTEGER,
    seconds        REAL,                    -- of film
    work_seconds   REAL,
    play_failed_at INTEGER,                 -- a device could not play it: the original is sent instead
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX media_version_one ON media_version(media_file_id, profile_id);
CREATE INDEX media_version_state ON media_version(state);
CREATE INDEX media_version_item ON media_version(item_id);

-- A download that is a kept version, sent as it is; and the one the person chose (0: the original).
ALTER TABLE offline_download ADD COLUMN version_id INTEGER;
ALTER TABLE offline_download ADD COLUMN wanted_version INTEGER;

-- The profiles a title is made with: its own choice, else its library's.
CREATE VIEW title_profile AS
    SELECT t.id AS title_id, lc.profile_id, lc.since
      FROM title t JOIN library_conversion lc ON lc.library_id = t.library_id WHERE t.own_conversion = 0
    UNION ALL
    SELECT t.id, tc.profile_id, tc.since
      FROM title t JOIN title_conversion tc ON tc.title_id = t.id WHERE t.own_conversion = 1;
