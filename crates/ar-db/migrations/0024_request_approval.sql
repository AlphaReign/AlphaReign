-- A request can wait for an admin ('pending') and can be turned down ('declined').
CREATE TABLE request_new (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    title_id    INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    state       TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('pending', 'active', 'done', 'cancelled', 'declined')),
    created_at  INTEGER NOT NULL,
    closed_at   INTEGER,
    keep_ahead  INTEGER
) STRICT;
INSERT INTO request_new (id, user_id, title_id, state, created_at, closed_at, keep_ahead)
    SELECT id, user_id, title_id, state, created_at, closed_at, keep_ahead FROM request;
DROP TABLE request;
ALTER TABLE request_new RENAME TO request;
CREATE INDEX request_user ON request(user_id, state);
CREATE INDEX request_title ON request(title_id, state);
