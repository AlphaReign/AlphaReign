-- Keep track of where each other name of a title came from, so that refreshing a series from
-- TMDB replaces only TMDB's names and leaves the names found at AniDB in place.
ALTER TABLE title_alias ADD COLUMN source TEXT NOT NULL DEFAULT 'tmdb';

UPDATE title_alias SET source = 'anidb'
 WHERE title_id IN (SELECT title_id FROM external_id WHERE source = 'anidb');

-- Give season_search the STRICT type check every other table has.
CREATE TABLE season_search_strict (
    title_id    INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    season      INTEGER NOT NULL,
    searched_at INTEGER NOT NULL,
    done_at     INTEGER,
    PRIMARY KEY (title_id, season)
) STRICT;
INSERT INTO season_search_strict (title_id, season, searched_at, done_at)
  SELECT title_id, season, searched_at, done_at FROM season_search;
DROP TABLE season_search;
ALTER TABLE season_search_strict RENAME TO season_search;

-- Releases whose rejection was cleared by 0044 or 0045 kept their old grabbed_at mark and
-- could still not be taken again. Clear grabbed_at where no active or finished download holds it.
UPDATE release SET grabbed_at = NULL
 WHERE rejected_reason IS NULL
   AND grabbed_at IS NOT NULL
   AND guid NOT IN (SELECT guid FROM blocklist)
   AND NOT EXISTS (
       SELECT 1 FROM download d
        WHERE d.release_id = release.id
          AND d.state NOT IN ('failed', 'cancelled')
   );

-- Someone who asks again for what they have seen wants to watch it again. From this moment on
-- (seconds) a watched mark counts for the request; NULL: every mark counts. The marks stay.
ALTER TABLE request ADD COLUMN watched_from INTEGER;

-- Files whose index of keyframes was not found are read once more: more kinds of index are
-- understood now, and without one a file is converted instead of only repackaged. So are files
-- that were called unreadable because the disk was slow to answer.
DELETE FROM media_facts WHERE keyframes IS NULL OR length(keyframes) = 0 OR error IS NOT NULL;
