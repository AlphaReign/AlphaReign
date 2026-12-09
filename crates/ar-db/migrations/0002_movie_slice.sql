-- Phase 2: catalogue, files, requests, search, downloads, media servers, watch state.

CREATE TABLE quality_profile (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    qualities   TEXT NOT NULL,            -- JSON list of quality names, best first
    created_at  INTEGER NOT NULL
) STRICT;

INSERT INTO quality_profile (name, qualities, created_at) VALUES
    ('Any', '["Remux-2160p","Bluray-2160p","WEB-2160p","HDTV-2160p","Remux-1080p","Bluray-1080p","WEB-1080p","HDTV-1080p","Bluray-720p","WEB-720p","HDTV-720p","Bluray-480p","WEB-480p","DVD","SDTV"]', unixepoch()),
    ('HD-1080p', '["Remux-1080p","Bluray-1080p","WEB-1080p","HDTV-1080p"]', unixepoch()),
    ('Ultra-HD', '["Remux-2160p","Bluray-2160p","WEB-2160p","HDTV-2160p"]', unixepoch()),
    ('HD - 720p/1080p', '["Bluray-1080p","WEB-1080p","HDTV-1080p","Bluray-720p","WEB-720p","HDTV-720p"]', unixepoch());

CREATE TABLE library (
    id                  INTEGER PRIMARY KEY,
    name                TEXT NOT NULL UNIQUE,
    kind                TEXT NOT NULL CHECK (kind IN ('movie', 'series', 'anime', 'music')),
    folder              TEXT NOT NULL UNIQUE,   -- relative to <data>/libraries
    retention           TEXT NOT NULL DEFAULT 'keep' CHECK (retention IN ('keep', 'jit')),
    keep_ahead          INTEGER,                -- NULL uses the global setting
    quality_profile_id  INTEGER NOT NULL REFERENCES quality_profile(id),
    created_at          INTEGER NOT NULL
) STRICT;

-- One row per movie, series or artist. Kept for good, also when no file is on disk.
CREATE TABLE title (
    id               INTEGER PRIMARY KEY,
    kind             TEXT NOT NULL CHECK (kind IN ('movie', 'series', 'artist')),
    library_id       INTEGER REFERENCES library(id) ON DELETE SET NULL,
    name             TEXT NOT NULL,
    original_name    TEXT,
    sort_name        TEXT NOT NULL,
    year             INTEGER,
    overview         TEXT,
    status           TEXT,
    runtime_minutes  INTEGER,
    release_date     TEXT,
    poster_path      TEXT,                      -- path at the metadata source
    backdrop_path    TEXT,
    retention        TEXT CHECK (retention IN ('keep', 'jit')),   -- NULL follows the library
    added_at         INTEGER NOT NULL,
    refreshed_at     INTEGER
) STRICT;
CREATE INDEX title_kind ON title(kind, sort_name);

CREATE TABLE external_id (
    title_id  INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    source    TEXT NOT NULL,                    -- tmdb_movie, tmdb_tv, imdb, tvdb, anidb, musicbrainz
    value     TEXT NOT NULL,
    PRIMARY KEY (title_id, source),
    UNIQUE (source, value)
) STRICT;

-- The unit that has a file: a movie, an episode or a track.
CREATE TABLE item (
    id                INTEGER PRIMARY KEY,
    title_id          INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    kind              TEXT NOT NULL CHECK (kind IN ('movie', 'episode', 'track')),
    season_number     INTEGER,
    episode_number    INTEGER,
    absolute_number   INTEGER,
    name              TEXT,
    air_date          TEXT,
    state             TEXT NOT NULL DEFAULT 'not_on_disk' CHECK (state IN
                        ('not_on_disk', 'wanted', 'downloading', 'on_disk', 'watched', 'deleted', 'unavailable')),
    state_changed_at  INTEGER NOT NULL,
    state_detail      TEXT                      -- why it is unavailable, or what is happening now
) STRICT;
CREATE INDEX item_title ON item(title_id, season_number, episode_number);
CREATE INDEX item_state ON item(state);

CREATE TABLE media_file (
    id             INTEGER PRIMARY KEY,
    item_id        INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    library_id     INTEGER NOT NULL REFERENCES library(id),
    path           TEXT NOT NULL,               -- relative to the library folder
    size_bytes     INTEGER NOT NULL,
    quality        TEXT,
    release_name   TEXT,
    release_group  TEXT,
    media_info     TEXT,                        -- JSON from ffprobe
    added_at       INTEGER NOT NULL,
    deleted_at     INTEGER                      -- set when the file is removed; the row stays as history
) STRICT;
CREATE INDEX media_file_item ON media_file(item_id);

CREATE TABLE request (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    title_id    INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    state       TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'done', 'cancelled')),
    created_at  INTEGER NOT NULL,
    closed_at   INTEGER
) STRICT;
CREATE INDEX request_user ON request(user_id, state);
CREATE INDEX request_title ON request(title_id, state);

CREATE TABLE request_item (
    request_id  INTEGER NOT NULL REFERENCES request(id) ON DELETE CASCADE,
    item_id     INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    PRIMARY KEY (request_id, item_id)
) STRICT;
CREATE INDEX request_item_item ON request_item(item_id);

CREATE TABLE indexer (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    kind            TEXT NOT NULL CHECK (kind IN ('newznab', 'torznab')),
    url             TEXT NOT NULL,
    api_key         TEXT NOT NULL DEFAULT '',
    categories      TEXT NOT NULL DEFAULT '[]', -- JSON list of category numbers
    enabled         INTEGER NOT NULL DEFAULT 1,
    priority        INTEGER NOT NULL DEFAULT 25,
    failures        INTEGER NOT NULL DEFAULT 0,
    disabled_until  INTEGER,
    last_error      TEXT,
    created_at      INTEGER NOT NULL
) STRICT;

CREATE TABLE usenet_server (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL UNIQUE,
    host         TEXT NOT NULL,
    port         INTEGER NOT NULL,
    tls          INTEGER NOT NULL DEFAULT 1,
    username     TEXT NOT NULL DEFAULT '',
    password     TEXT NOT NULL DEFAULT '',
    connections  INTEGER NOT NULL DEFAULT 16,
    priority     INTEGER NOT NULL DEFAULT 0,    -- 0 is tried first
    enabled      INTEGER NOT NULL DEFAULT 1,
    created_at   INTEGER NOT NULL
) STRICT;

-- Search results kept so a failed download can move to the next best one.
CREATE TABLE release (
    id               INTEGER PRIMARY KEY,
    item_id          INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    indexer_id       INTEGER REFERENCES indexer(id) ON DELETE SET NULL,
    protocol         TEXT NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    title            TEXT NOT NULL,
    guid             TEXT NOT NULL,
    download_url     TEXT NOT NULL,
    size_bytes       INTEGER NOT NULL DEFAULT 0,
    published_at     INTEGER,
    quality          TEXT,
    release_group    TEXT,
    score            INTEGER NOT NULL DEFAULT 0,
    rejected_reason  TEXT,                      -- NULL means it may be grabbed
    grabbed_at       INTEGER,
    found_at         INTEGER NOT NULL,
    UNIQUE (item_id, guid)
) STRICT;
CREATE INDEX release_item ON release(item_id, rejected_reason, score);

CREATE TABLE download (
    id           INTEGER PRIMARY KEY,
    item_id      INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    release_id   INTEGER REFERENCES release(id) ON DELETE SET NULL,
    protocol     TEXT NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    name         TEXT NOT NULL,
    state        TEXT NOT NULL CHECK (state IN
                   ('queued', 'downloading', 'verifying', 'repairing', 'unpacking', 'importing',
                    'imported', 'failed', 'cancelled', 'paused')),
    total_bytes  INTEGER NOT NULL DEFAULT 0,
    done_bytes   INTEGER NOT NULL DEFAULT 0,
    folder       TEXT,                          -- relative to <data>/downloads
    error        TEXT,
    created_at   INTEGER NOT NULL,
    started_at   INTEGER,
    finished_at  INTEGER
) STRICT;
CREATE INDEX download_state ON download(state);
CREATE INDEX download_item ON download(item_id);

CREATE TABLE blocklist (
    id             INTEGER PRIMARY KEY,
    item_id        INTEGER REFERENCES item(id) ON DELETE CASCADE,
    guid           TEXT NOT NULL,
    release_title  TEXT NOT NULL,
    reason         TEXT NOT NULL,
    at             INTEGER NOT NULL
) STRICT;
CREATE INDEX blocklist_guid ON blocklist(guid);

CREATE TABLE history (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    kind      TEXT NOT NULL,                    -- requested, grabbed, download_failed, imported, watched, deleted, ...
    title_id  INTEGER REFERENCES title(id) ON DELETE CASCADE,
    item_id   INTEGER REFERENCES item(id) ON DELETE CASCADE,
    user_id   INTEGER REFERENCES user(id) ON DELETE SET NULL,
    message   TEXT NOT NULL,
    data      TEXT
) STRICT;
CREATE INDEX history_at ON history(at);
CREATE INDEX history_title ON history(title_id, at);

CREATE TABLE media_server (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('plex', 'jellyfin')),
    name        TEXT NOT NULL UNIQUE,
    url         TEXT NOT NULL,
    token       TEXT NOT NULL,
    enabled     INTEGER NOT NULL DEFAULT 1,
    last_error  TEXT,
    created_at  INTEGER NOT NULL
) STRICT;

-- Which section of a media server shows an AlphaReign library.
CREATE TABLE library_link (
    media_server_id  INTEGER NOT NULL REFERENCES media_server(id) ON DELETE CASCADE,
    library_id       INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    server_key       TEXT NOT NULL,             -- Plex section key or Jellyfin library id
    PRIMARY KEY (media_server_id, library_id)
) STRICT;

-- Which account on a media server is an AlphaReign user.
CREATE TABLE linked_account (
    user_id          INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    media_server_id  INTEGER NOT NULL REFERENCES media_server(id) ON DELETE CASCADE,
    server_user_id   TEXT NOT NULL,
    server_username  TEXT,
    PRIMARY KEY (media_server_id, server_user_id)
) STRICT;
CREATE INDEX linked_account_user ON linked_account(user_id);

CREATE TABLE watch_state (
    user_id          INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    item_id          INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    played_at        INTEGER NOT NULL,          -- when the media server marked it played
    media_server_id  INTEGER REFERENCES media_server(id) ON DELETE SET NULL,
    PRIMARY KEY (user_id, item_id)
) STRICT;
