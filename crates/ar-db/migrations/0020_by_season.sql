-- A just-in-time library that works a season at a time: the whole season the person is
-- watching is fetched and kept until all of it is watched.
ALTER TABLE library ADD COLUMN by_season INTEGER NOT NULL DEFAULT 0;
