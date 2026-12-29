-- What a device could not play, and the way that played instead (ar-stream, recovery): the next start of
-- the file on that device begins there. Forgotten when the file, the app or the server is another one.
CREATE TABLE way_that_played (
    device_key     TEXT NOT NULL,
    media_file_id  INTEGER NOT NULL REFERENCES media_file(id) ON DELETE CASCADE,
    app_version    TEXT NOT NULL,
    server_version TEXT NOT NULL,
    size_bytes     INTEGER NOT NULL,
    modified_at    INTEGER NOT NULL,
    failed         TEXT NOT NULL,             -- JSON: [[file, way], ...]; minus the id of a kept version
    file           INTEGER NOT NULL,          -- what played
    way            TEXT NOT NULL,             -- direct, remux, transcode, surest
    at             INTEGER NOT NULL,
    PRIMARY KEY (device_key, media_file_id)
) STRICT;
