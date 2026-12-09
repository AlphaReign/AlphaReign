-- When a series that AniDB alone knows was last fetched from AniDB. Such a series has an
-- 'anidb' external id and no TMDB one.
ALTER TABLE title ADD COLUMN anidb_refreshed_at INTEGER;
