-- An episode that waits for a season pack another episode is downloading.
-- It holds the id of that download until the pack is imported or fails.
ALTER TABLE item ADD COLUMN pack_download_id INTEGER;
