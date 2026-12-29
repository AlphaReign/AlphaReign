-- Parts of an episode to skip that the chapters do not name (ar-stream, skips). JSON:
-- [{"kind": "intro", "start": 61.2, "end": 151.0}, ...], [] when nothing was found, NULL when nobody looked.
-- Written with the facts, and gone with them when the file is another one.
ALTER TABLE media_facts ADD COLUMN sound_marks TEXT;      -- the same sound in several episodes of the season
ALTER TABLE media_facts ADD COLUMN service_marks TEXT;    -- from outside, only when an admin switched it on
ALTER TABLE media_facts ADD COLUMN service_at INTEGER;    -- when it was asked
