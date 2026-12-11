-- A single episode named "Title #05 S01" or "Title 05 S01" was read as a whole season, and the
-- import then found no file "for season 1 episode 5" and blocked the release for good. The name
-- is now read as the episode: such entries go, and the stored releases may be taken again.
CREATE TEMP TABLE misread_packs AS
  SELECT guid FROM blocklist WHERE reason LIKE 'The release holds no file for season %';
DELETE FROM blocklist WHERE reason LIKE 'The release holds no file for season %';
-- A release still blocked for another reason stays as it is.
UPDATE release SET rejected_reason = NULL, grabbed_at = NULL
 WHERE guid IN (SELECT guid FROM misread_packs)
   AND rejected_reason LIKE 'It failed to download:%'
   AND guid NOT IN (SELECT guid FROM blocklist);
DROP TABLE misread_packs;
