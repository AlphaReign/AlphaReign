-- An indexer can be a site described by a definition. `definition` is the id of that
-- definition and `config` what the admin filled in for it, as JSON: user name, cookie, choices.
ALTER TABLE indexer ADD COLUMN definition TEXT;
ALTER TABLE indexer ADD COLUMN config TEXT NOT NULL DEFAULT '{}';
