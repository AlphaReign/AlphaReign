-- Faults of the moment that versions before 0.1.5 blocked for good, and that 0044 did not look
-- for: the NZB file could not be fetched or read, the download link could not be found, a
-- Usenet server or the disk gave an error, the torrent could not be added or stopped with an
-- error. 0.1.5 and later keep such a release off for 12 hours only. A release blocked for good
-- after failing three times ("(it failed 3 times)") stays as it is.
CREATE TEMP TABLE moment_blocked AS
  SELECT id, guid FROM blocklist
   WHERE until IS NULL
     AND reason NOT LIKE '%(it failed % times)'
     AND ((reason LIKE 'the NZB file %' AND reason NOT LIKE 'the NZB file is not usable%')
          OR reason LIKE 'the download link could not be found%'
          OR reason LIKE 'the server could not be used:%'
          OR reason LIKE 'file error:%'
          OR reason LIKE 'the torrent could not be added%'
          OR reason LIKE 'the torrent stopped with an error%');
DELETE FROM blocklist WHERE id IN (SELECT id FROM moment_blocked);
-- A release still blocked for another reason stays as it is.
UPDATE release SET rejected_reason = NULL, grabbed_at = NULL
 WHERE guid IN (SELECT guid FROM moment_blocked)
   AND rejected_reason LIKE 'It failed to download:%'
   AND guid NOT IN (SELECT guid FROM blocklist);
DROP TABLE moment_blocked;
