-- What one person chose for themself: light or dark, and the colour scheme. JSON.
ALTER TABLE user ADD COLUMN preferences TEXT NOT NULL DEFAULT '{}';
