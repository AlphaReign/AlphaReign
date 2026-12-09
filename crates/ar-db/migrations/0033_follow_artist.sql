-- Who follows an artist: albums that come out after that day are requested for this person.
ALTER TABLE title ADD COLUMN follow_user_id INTEGER REFERENCES user(id) ON DELETE SET NULL;
ALTER TABLE title ADD COLUMN followed_at INTEGER;
