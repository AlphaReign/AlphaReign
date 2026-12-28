-- Another release that is right but for a few minutes that are missing: it does not take the place of
-- the file by itself, and a person can take it (ar-rules). One for a case.
CREATE TABLE file_offer (
    case_id      INTEGER PRIMARY KEY REFERENCES file_case(id) ON DELETE CASCADE,
    download_id  INTEGER NOT NULL REFERENCES download(id) ON DELETE CASCADE,
    why          TEXT NOT NULL,                  -- how much shorter, in words
    whole        INTEGER NOT NULL DEFAULT 1,     -- 0: a season pack that was stopped after its first episodes
    taken        INTEGER NOT NULL DEFAULT 0,     -- a person took it: it may be that much shorter
    created_at   INTEGER NOT NULL
) STRICT;
CREATE INDEX file_offer_download ON file_offer(download_id);
-- The files of this download stay while it is offered.
ALTER TABLE download ADD COLUMN held INTEGER NOT NULL DEFAULT 0;

-- Torrents that were refused for their length before this update and still seed: no need to fetch them again.
-- The note says "<release>: It has 23 minutes, the file there has 25.", in whole minutes.
INSERT OR IGNORE INTO file_offer (case_id, download_id, why, created_at)
SELECT c.id, d.id, substr(c.note, length(d.name) + 3), CAST(strftime('%s', 'now') AS INTEGER)
  FROM file_case c JOIN download d
    ON d.for_rule > 0 AND d.state = 'failed' AND d.seeding = 1
   AND substr(c.note, 1, length(d.name) + 9) = d.name || ': It has '
 WHERE c.state IN ('searching', 'given_up') AND instr(c.note, ' minutes, the file there has ') > 0
   AND CAST(substr(c.note, length(d.name) + 10) AS REAL)
       >= 0.87 * CAST(substr(c.note, instr(c.note, ' minutes, the file there has ') + 29) AS REAL)
 ORDER BY d.id DESC;
UPDATE download SET held = 1 WHERE id IN (SELECT download_id FROM file_offer);
