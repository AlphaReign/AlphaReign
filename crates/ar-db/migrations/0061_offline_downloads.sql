-- Rules and items a device keeps on its own storage for offline watching, and the events it sends
-- back when it reconnects.

ALTER TABLE play ADD COLUMN offline INTEGER NOT NULL DEFAULT 0;

CREATE TABLE offline_rule (
    id             INTEGER PRIMARY KEY,
    user_id        INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    device_id      INTEGER REFERENCES device(id) ON DELETE CASCADE,
    device_key     TEXT NOT NULL,
    title_id       INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    scope          TEXT NOT NULL CHECK (scope IN ('all', 'season', 'unwatched')),
    season_number  INTEGER,
    keep_count     INTEGER,
    quality        TEXT NOT NULL DEFAULT 'original',
    profile_json   TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
) STRICT;
CREATE INDEX offline_rule_device ON offline_rule(user_id, device_key);
CREATE INDEX offline_rule_title ON offline_rule(title_id);

CREATE TABLE offline_download (
    id             INTEGER PRIMARY KEY,
    token          TEXT NOT NULL UNIQUE,
    user_id        INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    device_id      INTEGER REFERENCES device(id) ON DELETE CASCADE,
    device_key     TEXT NOT NULL,
    rule_id        INTEGER REFERENCES offline_rule(id) ON DELETE SET NULL,
    title_id       INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    item_id        INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    quality        TEXT NOT NULL DEFAULT 'original',
    profile_json   TEXT NOT NULL,
    state          TEXT NOT NULL CHECK (state IN ('waiting_for_server', 'preparing', 'ready', 'downloaded', 'failed')),
    media_file_id  INTEGER REFERENCES media_file(id) ON DELETE SET NULL,
    prepared_key   TEXT,
    method         TEXT NOT NULL DEFAULT 'direct',
    container      TEXT NOT NULL DEFAULT 'mp4',
    size_bytes     INTEGER,
    error          TEXT,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    UNIQUE (user_id, device_key, item_id)
) STRICT;
CREATE INDEX offline_download_device ON offline_download(user_id, device_key);
CREATE INDEX offline_download_item ON offline_download(item_id, state);
CREATE INDEX offline_download_prepared ON offline_download(prepared_key);

CREATE TABLE offline_sync_event (
    user_id    INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    event_id   TEXT NOT NULL,
    synced_at  INTEGER NOT NULL,
    PRIMARY KEY (user_id, event_id)
) STRICT, WITHOUT ROWID;
