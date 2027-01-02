-- Moving over (docs/takeover.md): old folders beside the libraries that are here.

-- A title without a file follows its files into the library the import made for their folder. Where it was before, to go
-- back there when that library is taken away. from_library: NULL when it was in none, or that one is gone. Ids of a
-- library that the takeover removed itself are written as minus the id in takeover_gone.
CREATE TABLE takeover_place (
    title_id     INTEGER PRIMARY KEY REFERENCES title(id) ON DELETE CASCADE,
    from_library INTEGER REFERENCES library(id) ON DELETE SET NULL,
    library_id   INTEGER NOT NULL
) STRICT;

-- 1: the import made this library for an old folder. Its files can go into another one by the Go.
ALTER TABLE hands_off_library ADD COLUMN made INTEGER NOT NULL DEFAULT 0;
UPDATE hands_off_library SET made = 1
 WHERE library_id IN (SELECT b.id FROM library b JOIN takeover_line l ON json_extract(l.data, '$.library.folder') = b.folder
                       WHERE l.part = 'library' AND l.plan = 'take' AND l.result = 'done' AND l.note IS NULL);

-- A library that went because its files are all in others now, as it was, to come back with an undo.
CREATE TABLE takeover_gone (
    id     INTEGER PRIMARY KEY,
    name   TEXT NOT NULL,
    folder TEXT NOT NULL,
    -- Its rows by table, as JSON.
    rows   TEXT NOT NULL,
    at     INTEGER NOT NULL
) STRICT;

-- Into which library the files of an old folder go, as JSON: {"library": other library, or null to stay}.
ALTER TABLE takeover_list ADD COLUMN into_libraries TEXT NOT NULL DEFAULT '{}';
-- The library a title goes to. NULL: it stays in its own.
ALTER TABLE takeover_list_title ADD COLUMN into_library INTEGER;
-- 1: path is in that library already, after its folder went there.
ALTER TABLE takeover_list_step ADD COLUMN there INTEGER NOT NULL DEFAULT 0;
ALTER TABLE takeover_go_title ADD COLUMN into_library INTEGER;
-- The library becomes is in. NULL: the one of path.
ALTER TABLE takeover_go_step ADD COLUMN into_library INTEGER;

-- The folder inside the media folder that was the media folder before, when that is mounted one higher now. The libraries
-- have it in their own folder already; the downloads are still in it.
CREATE TABLE media_inside (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    folder TEXT NOT NULL
) STRICT;
