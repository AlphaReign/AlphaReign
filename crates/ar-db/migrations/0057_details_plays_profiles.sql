-- What the library is sorted and filtered by, fetched from TMDB beside a title's own details.
CREATE TABLE title_details (
    title_id    INTEGER PRIMARY KEY REFERENCES title(id) ON DELETE CASCADE,
    rating      REAL,                   -- TMDB's average, 0 to 10; NULL without votes
    age_rating  TEXT,                   -- as the country writes it: PG-13, TV-MA, 12
    age         INTEGER,                -- the youngest age that rating is for; NULL when unrated
    fetched_at  INTEGER NOT NULL
) STRICT;
CREATE TABLE title_genre (
    title_id  INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    name      TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY (title_id, name)
) STRICT, WITHOUT ROWID;
CREATE INDEX title_genre_name ON title_genre(name);
CREATE TABLE title_person (
    title_id   INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    person_id  INTEGER NOT NULL,        -- at TMDB
    name       TEXT NOT NULL,
    role       TEXT NOT NULL CHECK (role IN ('cast', 'director', 'creator')),
    place      INTEGER NOT NULL,        -- order in the credits
    PRIMARY KEY (title_id, person_id, role)
) STRICT, WITHOUT ROWID;
CREATE INDEX title_person_person ON title_person(person_id);

-- Every time somebody watched something in AlphaReign. One row for one sitting: a new stream of the
-- same item on the same device soon after goes on in the same row. Names are kept, so a play is still
-- readable when the title is gone.
CREATE TABLE play (
    id             INTEGER PRIMARY KEY,
    user_id        INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    profile_id     INTEGER,
    item_id        INTEGER REFERENCES item(id) ON DELETE SET NULL,
    title_id       INTEGER REFERENCES title(id) ON DELETE SET NULL,
    title_name     TEXT NOT NULL,
    item_name      TEXT,                -- S01E02 and its name; NULL for a movie
    started_at     INTEGER NOT NULL,
    ended_at       INTEGER NOT NULL,    -- the last report
    seconds        INTEGER NOT NULL DEFAULT 0,   -- watched, pauses left out
    from_position  REAL NOT NULL,
    to_position    REAL NOT NULL,
    duration       REAL,
    finished       INTEGER NOT NULL DEFAULT 0,
    device_id      INTEGER REFERENCES device(id) ON DELETE SET NULL,
    device         TEXT NOT NULL,       -- the device's name, or the browser and system
    remote         INTEGER NOT NULL DEFAULT 0,
    method         TEXT NOT NULL,       -- direct, remux or transcode: the last way used
    reasons        TEXT NOT NULL DEFAULT '[]',
    video_codec    TEXT,
    height         INTEGER,
    hardware       TEXT
) STRICT;
CREATE INDEX play_user ON play(user_id, started_at);
CREATE INDEX play_item ON play(item_id);

-- Profiles under one account ("Who's watching?"). The tables only: nothing reads them yet, and no
-- limit in them is enforced.
CREATE TABLE profile (
    id             INTEGER PRIMARY KEY,
    user_id        INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    name           TEXT NOT NULL COLLATE NOCASE,
    colour         TEXT,
    child          INTEGER NOT NULL DEFAULT 0,
    max_age        INTEGER,             -- titles rated above it are hidden; NULL is no limit
    show_unrated   INTEGER NOT NULL DEFAULT 0,
    all_libraries  INTEGER NOT NULL DEFAULT 1,
    position       INTEGER NOT NULL DEFAULT 0,
    created_at     INTEGER NOT NULL,
    UNIQUE (user_id, name)
) STRICT;
CREATE TABLE profile_library (
    profile_id  INTEGER NOT NULL REFERENCES profile(id) ON DELETE CASCADE,
    library_id  INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    PRIMARY KEY (profile_id, library_id)
) STRICT, WITHOUT ROWID;
-- The PIN that leaves a child's profile, hashed as passwords are. One for the account.
ALTER TABLE user ADD COLUMN profile_pin_hash TEXT;
-- The profile a device or a browser is in. The server decides by this, not by what a request says.
ALTER TABLE device ADD COLUMN profile_id INTEGER REFERENCES profile(id) ON DELETE SET NULL;
ALTER TABLE session ADD COLUMN profile_id INTEGER REFERENCES profile(id) ON DELETE SET NULL;
