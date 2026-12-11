-- Earlier versions put a release on the blocklist for faults that were not its own: the item
-- was no longer wanted, an admin stopped the download, no peer answered at that moment, the
-- downloader could not start, the disk was full, or no Usenet server answered. Those entries go,
-- and the stored releases may be taken again.
CREATE TEMP TABLE wrongly_blocked AS
  SELECT guid FROM blocklist
   WHERE reason IN ('The item is no longer wanted.', 'cancelled by an admin', 'no Usenet server is set up')
      OR reason LIKE 'no peer answered%'
      OR reason LIKE 'nothing arrived for %'
      OR reason LIKE 'the torrent downloader could not start%'
      OR reason LIKE 'not enough disk space%'
      OR reason LIKE 'no Usenet server could be reached%'
      OR reason LIKE 'the release is gone from the database%';
DELETE FROM blocklist WHERE guid IN (SELECT guid FROM wrongly_blocked)
   AND (reason IN ('The item is no longer wanted.', 'cancelled by an admin', 'no Usenet server is set up')
      OR reason LIKE 'no peer answered%'
      OR reason LIKE 'nothing arrived for %'
      OR reason LIKE 'the torrent downloader could not start%'
      OR reason LIKE 'not enough disk space%'
      OR reason LIKE 'no Usenet server could be reached%'
      OR reason LIKE 'the release is gone from the database%');
-- A release still blocked for another reason stays as it is.
UPDATE release SET rejected_reason = NULL
 WHERE guid IN (SELECT guid FROM wrongly_blocked)
   AND rejected_reason LIKE 'It failed to download:%'
   AND guid NOT IN (SELECT guid FROM blocklist);
DROP TABLE wrongly_blocked;
