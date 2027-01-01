-- Where a replaced file is kept for a while, as a path in its library, so that it can be put back
-- (docs/nightly-search.md). Null: it is not kept, or nobody noted where.
ALTER TABLE media_file ADD COLUMN kept_path TEXT;
