-- Episodes go in "Season 01" folders. Off puts them straight in the series folder.
ALTER TABLE library ADD COLUMN season_folders INTEGER NOT NULL DEFAULT 1;
-- The indexers a library prefers, as a JSON array of indexer ids, best first.
ALTER TABLE library ADD COLUMN indexers TEXT NOT NULL DEFAULT '[]';
-- Search only the indexers in that list.
ALTER TABLE library ADD COLUMN indexers_only INTEGER NOT NULL DEFAULT 0;
