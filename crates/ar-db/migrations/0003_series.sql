-- Phase 3: series, episodes and keep-ahead.

-- One row per episode of a series; a refresh updates rows in place.
CREATE UNIQUE INDEX item_episode ON item(title_id, season_number, episode_number) WHERE kind = 'episode';

ALTER TABLE item ADD COLUMN runtime_minutes INTEGER;

-- How many episodes to keep ahead for this request. NULL follows the library, then the global setting.
ALTER TABLE request ADD COLUMN keep_ahead INTEGER;
