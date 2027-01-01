-- The search of the night (docs/nightly-search.md): what failed in it, and how many better files it had places for.

-- A download of a night that failed. Its places go to others, and its episodes are looked for again.
CREATE TABLE night_failed (
    run_id      INTEGER NOT NULL REFERENCES night_run(id) ON DELETE CASCADE,
    item_id     INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    download_id INTEGER NOT NULL,
    release     TEXT NOT NULL,
    why         TEXT NOT NULL,
    at          INTEGER NOT NULL,
    PRIMARY KEY (run_id, item_id, download_id)
);
CREATE INDEX night_failed_item ON night_failed(item_id);
-- 1: left out only because the night had no place for it. It is looked for when one is given back.
ALTER TABLE night_item ADD COLUMN no_place INTEGER NOT NULL DEFAULT 0;
-- How many better files the night may bring, and what that follows from: files (the setting), room or time.
ALTER TABLE night_run ADD COLUMN most INTEGER;
ALTER TABLE night_run ADD COLUMN most_why TEXT;

-- Season packs were refused because no file in them seemed to be the episode: where only the later seasons of a series
-- are numbered otherwise, the files of the first were not matched, and videos without an ending were not seen. Those
-- marks go, once. What a person blocked, and what was refused for another reason, stays.
CREATE TEMP TABLE packs_without_files AS
  SELECT id, item_id, guid FROM blocklist
   WHERE reason LIKE 'The release holds no file for%' OR reason LIKE '%The season pack holds no file for it.';
DELETE FROM blocklist WHERE id IN (SELECT id FROM packs_without_files);
UPDATE item SET packs_refused_at = NULL WHERE packs_refused_at IS NOT NULL;
UPDATE release SET rejected_reason = NULL, grabbed_at = NULL
 WHERE (rejected_reason LIKE '%The release holds no file for%'
        OR rejected_reason LIKE '%The season pack holds no file for it.'
        OR rejected_reason LIKE 'A season pack did not hold this episode before%')
   AND guid NOT IN (SELECT guid FROM blocklist WHERE rule_key IS NULL);
-- The one that was taken for an episode keeps no reason, only that it was taken.
UPDATE release SET grabbed_at = NULL
 WHERE rejected_reason IS NULL AND grabbed_at IS NOT NULL
   AND EXISTS (SELECT 1 FROM download d JOIN release own ON own.id = d.release_id
                WHERE own.guid = release.guid AND d.state = 'failed'
                  AND (d.error LIKE 'The release holds no file for%' OR d.error LIKE '%The season pack holds no file for it.')
                  AND (d.item_id = release.item_id
                       OR EXISTS (SELECT 1 FROM pack_item p WHERE p.download_id = d.id AND p.item_id = release.item_id)));
-- Nor do they count as tries for a better file, of which there are three in 30 days.
DELETE FROM pack_item WHERE download_id IN (
    SELECT id FROM download WHERE state = 'failed' AND (error LIKE 'The release holds no file for%'
                                                        OR error LIKE '%The season pack holds no file for it.'));
UPDATE download SET wish = NULL
 WHERE wish IS NOT NULL AND state = 'failed' AND (error LIKE 'The release holds no file for%'
                                                  OR error LIKE '%The season pack holds no file for it.');
DROP TABLE packs_without_files;
