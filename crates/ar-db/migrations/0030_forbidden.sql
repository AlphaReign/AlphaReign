-- Words a release must not have, for a library and for one title. JSON lists.
ALTER TABLE library ADD COLUMN forbidden TEXT NOT NULL DEFAULT '[]';
ALTER TABLE title ADD COLUMN forbidden TEXT NOT NULL DEFAULT '[]';
