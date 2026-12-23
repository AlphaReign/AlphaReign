-- The pictures people upload for themselves: square, encoded anew by the server. In the database, so
-- that a backup holds them.
CREATE TABLE avatar (
    id          TEXT PRIMARY KEY,       -- random; a new picture has a new id, so pages may keep it
    user_id     INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    jpeg        BLOB NOT NULL,
    created_at  INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX avatar_user ON avatar(user_id);
-- An id in `avatar`, or the name of a ready-made one. NULL: the first letters of the name.
ALTER TABLE user ADD COLUMN avatar TEXT;
