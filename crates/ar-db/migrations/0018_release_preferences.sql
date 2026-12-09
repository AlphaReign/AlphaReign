-- What a library prefers in a release, best first: release groups, words, languages.
-- A JSON array of text. It decides among releases of the same quality.
ALTER TABLE library ADD COLUMN preferences TEXT NOT NULL DEFAULT '[]';
-- Take later episodes from the release group the season started with.
ALTER TABLE library ADD COLUMN same_group INTEGER NOT NULL DEFAULT 0;
UPDATE library SET same_group = 1 WHERE kind = 'anime';
-- The preferences a release matched, as a JSON array, for people to read.
ALTER TABLE release ADD COLUMN preferred TEXT NOT NULL DEFAULT '[]';
-- What a release must have to be taken at all, as a JSON array. Each entry is one word or
-- phrase, or several divided by "|" of which one is enough.
ALTER TABLE library ADD COLUMN required TEXT NOT NULL DEFAULT '[]';
-- A title's own preferences and requirements. They come before its library's.
ALTER TABLE title ADD COLUMN preferences TEXT NOT NULL DEFAULT '[]';
ALTER TABLE title ADD COLUMN required TEXT NOT NULL DEFAULT '[]';
