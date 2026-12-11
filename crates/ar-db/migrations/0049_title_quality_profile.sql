-- A title or series may use its own quality profile. NULL follows its library's.
ALTER TABLE title ADD COLUMN quality_profile_id INTEGER REFERENCES quality_profile(id) ON DELETE SET NULL;
