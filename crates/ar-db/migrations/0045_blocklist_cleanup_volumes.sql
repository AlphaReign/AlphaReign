-- Two more kinds of entry that were not the release's fault. "Missing volume … .part10.rar":
-- the post numbered volume 10 and up with an extra 0 (part010.rar), which AlphaReign now puts
-- right before unpacking. And "no longer wanted" written in other words or letters than the
-- clean-up of 0044 looked for. The stored releases may be taken again.
CREATE TEMP TABLE wrongly_blocked AS
  SELECT guid FROM blocklist
   WHERE reason LIKE '%no longer wanted%'
      OR reason LIKE '%Missing volume%.part10.rar%';
DELETE FROM blocklist WHERE guid IN (SELECT guid FROM wrongly_blocked)
   AND (reason LIKE '%no longer wanted%' OR reason LIKE '%Missing volume%.part10.rar%');
-- A release still blocked for another reason stays as it is.
UPDATE release SET rejected_reason = NULL
 WHERE guid IN (SELECT guid FROM wrongly_blocked)
   AND rejected_reason LIKE 'It failed to download:%'
   AND guid NOT IN (SELECT guid FROM blocklist);
DROP TABLE wrongly_blocked;
