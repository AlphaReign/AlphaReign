-- Settings that only one type of library has: an anime library's dual audio, AniDB and
-- absolute numbers; a movie library's wait after release; a music library's album kinds.
-- JSON, so that a new setting of a type needs no new column. An empty object is every default.
ALTER TABLE library ADD COLUMN type_settings TEXT NOT NULL DEFAULT '{}';
