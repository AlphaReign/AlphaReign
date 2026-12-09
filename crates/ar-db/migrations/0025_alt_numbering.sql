-- The season and number an episode has in another common ordering of its series, where that
-- differs from the catalogue's: releases are often numbered that way.
ALTER TABLE item ADD COLUMN alt_season INTEGER;
ALTER TABLE item ADD COLUMN alt_episode INTEGER;
