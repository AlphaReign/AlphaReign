-- The server's default order of the libraries, set by an admin (dragging in Settings, Libraries).
-- NULL: after the ordered ones, by kind and name. Each person may keep their own order in their
-- preferences; this is what they see until they do.
ALTER TABLE library ADD COLUMN position INTEGER;
