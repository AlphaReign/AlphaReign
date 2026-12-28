-- What a version was made with: another text than its profile's says that the profile was changed since.
ALTER TABLE media_version ADD COLUMN settings TEXT;
-- A ready one that is to be made anew stays in use until then: 1 it waits, 2 it is being made.
ALTER TABLE media_version ADD COLUMN again INTEGER NOT NULL DEFAULT 0;
-- Its picture was compared with the original's at so many places: how alike they are on average, and how
-- much of the detail is left (1: exactly, all).
ALTER TABLE media_version ADD COLUMN places INTEGER;
ALTER TABLE media_version ADD COLUMN likeness REAL;
ALTER TABLE media_version ADD COLUMN detail REAL;

-- Devices that could not play a version. It is left out for them, for their kind when two of a kind
-- failed, and for all (play_failed_at) when two kinds did.
CREATE TABLE version_failure (
    version_id  INTEGER NOT NULL,
    device_key  TEXT NOT NULL,
    device      TEXT NOT NULL,          -- its name
    kind        TEXT NOT NULL,          -- what it says it plays, as JSON
    at          INTEGER NOT NULL,
    PRIMARY KEY (version_id, device_key)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER media_version_gone AFTER DELETE ON media_version BEGIN
    DELETE FROM version_failure WHERE version_id = OLD.id;
END;

-- What encoding a film took: from pieces of it, or from the whole film once its version is made. The
-- numbers shown before existing files are converted come from here.
CREATE TABLE version_sample (
    media_file_id  INTEGER NOT NULL,
    quality        INTEGER NOT NULL,    -- the profile's
    height         INTEGER NOT NULL,    -- of the picture made, 0: as it is
    source_bytes   INTEGER NOT NULL,
    library_id     INTEGER NOT NULL,
    large          INTEGER NOT NULL,    -- the film is larger than 1080p
    bits           REAL NOT NULL,       -- a second, of the picture
    speed          REAL NOT NULL,       -- times the speed of watching
    usual_bits     REAL NOT NULL,       -- what was expected without knowing the film
    usual_speed    REAL NOT NULL,
    rest           REAL,                -- of a whole film: seconds of testing and checking for a second of it
    at             INTEGER NOT NULL,
    PRIMARY KEY (media_file_id, quality, height)
) STRICT, WITHOUT ROWID;
