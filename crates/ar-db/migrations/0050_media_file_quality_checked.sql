-- When a file whose quality was not recorded was read for its quality, so that each one is read once.
ALTER TABLE media_file ADD COLUMN quality_checked_at INTEGER;
