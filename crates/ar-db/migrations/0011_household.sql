-- Household users. A user can be switched off without losing their history, and can have
-- their own limit of titles in progress. A Plex user who is not the server's owner has
-- their own token for that server; with it AlphaReign reads what they, and nobody else, have watched.
ALTER TABLE user ADD COLUMN disabled INTEGER NOT NULL DEFAULT 0;
ALTER TABLE user ADD COLUMN title_limit INTEGER;
ALTER TABLE linked_account ADD COLUMN token TEXT;
