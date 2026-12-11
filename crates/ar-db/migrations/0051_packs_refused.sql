-- When a season pack turned out not to hold an item, so that later searches for it take single
-- episodes only.
ALTER TABLE item ADD COLUMN packs_refused_at INTEGER;

-- A season pack that held no file for the one episode it was taken for is not a bad release: it
-- is good for the season's other episodes. Those entries go, and the packs may be taken again.
CREATE TEMP TABLE packs_without_the_episode AS
  SELECT guid FROM blocklist WHERE reason LIKE 'The release holds no file for%';
DELETE FROM blocklist WHERE reason LIKE 'The release holds no file for%';
UPDATE release SET rejected_reason = NULL, grabbed_at = NULL
 WHERE guid IN (SELECT guid FROM packs_without_the_episode)
   AND rejected_reason LIKE 'It failed to download:%'
   AND guid NOT IN (SELECT guid FROM blocklist);
DROP TABLE packs_without_the_episode;
