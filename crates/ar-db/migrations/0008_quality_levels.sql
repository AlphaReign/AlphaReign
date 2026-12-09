-- Four quality levels a person chooses from without knowing release types: Any, 4K, 1080p, 720p.
-- Each prefers its own resolution and falls back one step, so a title still arrives when the
-- preferred one does not exist. They take the place of the first four profiles.
ALTER TABLE quality_profile ADD COLUMN built_in INTEGER NOT NULL DEFAULT 0;

-- The old mixed "HD - 720p/1080p" profile preferred 1080p; its libraries move to the 1080p level.
UPDATE library SET quality_profile_id = (SELECT id FROM quality_profile WHERE name = 'HD-1080p')
 WHERE quality_profile_id = (SELECT id FROM quality_profile WHERE name = 'HD - 720p/1080p')
   AND EXISTS (SELECT 1 FROM quality_profile WHERE name = 'HD-1080p');

UPDATE quality_profile SET name = '1080p' WHERE name = 'HD-1080p' AND NOT EXISTS (SELECT 1 FROM quality_profile WHERE name = '1080p');
UPDATE quality_profile SET name = '4K' WHERE name = 'Ultra-HD' AND NOT EXISTS (SELECT 1 FROM quality_profile WHERE name = '4K');
UPDATE quality_profile SET name = '720p' WHERE name = 'HD - 720p/1080p' AND NOT EXISTS (SELECT 1 FROM quality_profile WHERE name = '720p');

INSERT INTO quality_profile (name, qualities, created_at)
SELECT level, '[]', unixepoch() FROM (SELECT 'Any' AS level UNION ALL SELECT '4K' UNION ALL SELECT '1080p' UNION ALL SELECT '720p')
 WHERE NOT EXISTS (SELECT 1 FROM quality_profile WHERE name = level);

-- "Any" takes what there is, in the order most people would choose: a good 1080p first,
-- the huge 4K and remux copies after the 720p ones, and the low resolutions last.
UPDATE quality_profile SET built_in = 1, cutoff = NULL, upgrades_allowed = 0,
       qualities = '["Bluray-1080p","WEB-1080p","HDTV-1080p","Bluray-720p","WEB-720p","HDTV-720p","Bluray-2160p","WEB-2160p","HDTV-2160p","Remux-1080p","Remux-2160p","Bluray-480p","WEB-480p","DVD","SDTV"]'
 WHERE name = 'Any';
UPDATE quality_profile SET built_in = 1, cutoff = 'HDTV-2160p', upgrades_allowed = 1,
       qualities = '["Bluray-2160p","WEB-2160p","HDTV-2160p","Remux-2160p","Bluray-1080p","WEB-1080p","HDTV-1080p"]'
 WHERE name = '4K';
UPDATE quality_profile SET built_in = 1, cutoff = 'HDTV-1080p', upgrades_allowed = 1,
       qualities = '["Bluray-1080p","WEB-1080p","HDTV-1080p","Remux-1080p","Bluray-720p","WEB-720p","HDTV-720p"]'
 WHERE name = '1080p';
UPDATE quality_profile SET built_in = 1, cutoff = 'HDTV-720p', upgrades_allowed = 1,
       qualities = '["Bluray-720p","WEB-720p","HDTV-720p","Bluray-480p","WEB-480p","DVD","SDTV"]'
 WHERE name = '720p';
