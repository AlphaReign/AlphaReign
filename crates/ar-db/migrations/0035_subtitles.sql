-- The subtitle languages of a library, when they differ from the setting for all. NULL takes the setting.
ALTER TABLE library ADD COLUMN subtitle_languages TEXT;
-- A subtitle somebody said is wrong for a file: it is not taken for that item again.
CREATE TABLE subtitle_block (
    item_id   INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    file_id   INTEGER NOT NULL,
    language  TEXT NOT NULL,
    at        INTEGER NOT NULL,
    PRIMARY KEY (item_id, file_id)
) STRICT;
-- The subtitle that was written for a video, by language: to know which one to block.
CREATE TABLE subtitle_taken (
    item_id   INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    language  TEXT NOT NULL,
    file_id   INTEGER NOT NULL,
    at        INTEGER NOT NULL,
    PRIMARY KEY (item_id, language)
) STRICT;
