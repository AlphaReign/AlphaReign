-- Streaming: what is in each file, where its keyframes are, and where each viewer stopped.

-- Every stream of a file and its keyframe times, read in the background after a scan or import.
-- Kept apart from media_file so the file list stays small. size_bytes and modified_at tell
-- whether the file changed since it was read.
CREATE TABLE media_facts (
    media_file_id INTEGER PRIMARY KEY REFERENCES media_file(id) ON DELETE CASCADE,
    read_at       INTEGER NOT NULL,
    size_bytes    INTEGER NOT NULL,
    modified_at   INTEGER NOT NULL,
    facts         TEXT,                 -- JSON: container, duration, every stream; NULL when unreadable
    keyframes     BLOB,                 -- presentation times of the video keyframes, f64 seconds, little-endian
    keyframes_from TEXT,                -- where the keyframe times came from: mkv-cues, mp4-index, packets
    error         TEXT                  -- why the file could not be read
) STRICT;

-- Where a person stopped in an item, to resume there.
CREATE TABLE play_position (
    user_id    INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    item_id    INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    position   REAL NOT NULL,           -- seconds
    duration   REAL,                    -- seconds, when known
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_id)
) STRICT;
CREATE INDEX play_position_recent ON play_position(user_id, updated_at);
