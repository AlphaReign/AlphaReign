-- How far the new file for a case was read without an error, as JSON with its path: after a stop of the
-- server it goes on from there.
ALTER TABLE file_case ADD COLUMN proving TEXT;
