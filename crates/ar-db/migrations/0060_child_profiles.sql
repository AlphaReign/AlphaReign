-- A child's profile watches as a person of its own: a row in `user` without a password, under the
-- account it belongs to. So what it watched, where it stopped and its picture are its own, and
-- nobody can sign in as it.
ALTER TABLE user ADD COLUMN parent_id INTEGER REFERENCES user(id) ON DELETE CASCADE;
ALTER TABLE profile ADD COLUMN person_id INTEGER REFERENCES user(id) ON DELETE CASCADE;
CREATE INDEX user_parent ON user(parent_id);
