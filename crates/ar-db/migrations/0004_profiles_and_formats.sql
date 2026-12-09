-- Phase 4: editable quality profiles and custom formats.

-- The quality at which a file is good enough; NULL means the best quality in the profile.
ALTER TABLE quality_profile ADD COLUMN cutoff TEXT;
ALTER TABLE quality_profile ADD COLUMN upgrades_allowed INTEGER NOT NULL DEFAULT 0;
-- A release whose custom format score is below this is not taken.
ALTER TABLE quality_profile ADD COLUMN min_format_score INTEGER NOT NULL DEFAULT 0;
-- JSON object: custom format id -> score in this profile.
ALTER TABLE quality_profile ADD COLUMN format_scores TEXT NOT NULL DEFAULT '{}';

CREATE TABLE custom_format (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    conditions  TEXT NOT NULL,           -- JSON list of conditions
    created_at  INTEGER NOT NULL
) STRICT;

ALTER TABLE release ADD COLUMN format_score INTEGER NOT NULL DEFAULT 0;
-- JSON list of the names of the custom formats the release matched.
ALTER TABLE release ADD COLUMN formats TEXT NOT NULL DEFAULT '[]';
