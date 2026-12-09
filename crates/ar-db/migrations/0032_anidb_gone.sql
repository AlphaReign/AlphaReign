-- When AniDB's MyList was told that a file AlphaReign deleted is gone.
ALTER TABLE media_file ADD COLUMN anidb_gone_at INTEGER;
