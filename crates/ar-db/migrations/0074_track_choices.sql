-- The subtitles and the sound a person chose for a title, as what was chosen and not as the number of a track: files
-- differ. JSON: {"language", "kind", "title"}, or "off" for the subtitles. Null: never chosen.
CREATE TABLE track_choice (
    user_id     INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    title_id    INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    subtitle    TEXT,
    subtitle_at INTEGER NOT NULL DEFAULT 0,
    audio       TEXT,
    audio_at    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, title_id)
);
CREATE INDEX track_choice_title ON track_choice(title_id);
