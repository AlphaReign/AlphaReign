-- A download a person chose by hand from the release list. It is kept whatever the rules say.
ALTER TABLE download ADD COLUMN by_hand INTEGER NOT NULL DEFAULT 0;
