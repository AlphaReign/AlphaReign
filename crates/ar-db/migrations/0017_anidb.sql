-- What AniDB says about a file: which anime, episode and release group it is. A file is
-- known to AniDB by its size and its ED2K hash. `anidb_checked_at` is when AlphaReign last asked.
ALTER TABLE media_file ADD COLUMN ed2k TEXT;
ALTER TABLE media_file ADD COLUMN anidb_fid INTEGER;
ALTER TABLE media_file ADD COLUMN anidb_aid INTEGER;
ALTER TABLE media_file ADD COLUMN anidb_eid INTEGER;
ALTER TABLE media_file ADD COLUMN anidb_group TEXT;
ALTER TABLE media_file ADD COLUMN anidb_episode TEXT;
ALTER TABLE media_file ADD COLUMN anidb_checked_at INTEGER;
