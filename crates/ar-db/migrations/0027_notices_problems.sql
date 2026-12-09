-- What AlphaReign has to tell one person: their request was allowed, their title is ready.
CREATE TABLE notice (
    id        INTEGER PRIMARY KEY,
    user_id   INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    at        INTEGER NOT NULL,
    kind      TEXT NOT NULL,
    title_id  INTEGER REFERENCES title(id) ON DELETE CASCADE,
    message   TEXT NOT NULL,
    read_at   INTEGER
) STRICT;
CREATE INDEX notice_user ON notice(user_id, at);

-- Where a person wants those messages sent as well: an ntfy topic, a Discord channel or
-- any address that takes a JSON message. NULL means in the app only.
ALTER TABLE user ADD COLUMN notify_kind TEXT;
ALTER TABLE user ADD COLUMN notify_url TEXT;

-- A problem somebody reported with a file: the picture, the sound, the subtitles.
CREATE TABLE problem (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    item_id      INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('video', 'audio', 'subtitles', 'other')),
    note         TEXT NOT NULL DEFAULT '',
    at           INTEGER NOT NULL,
    state        TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'resolved')),
    resolution   TEXT,
    resolved_by  INTEGER REFERENCES user(id) ON DELETE SET NULL,
    resolved_at  INTEGER
) STRICT;
CREATE INDEX problem_state ON problem(state, at);
