-- Preparing a download for a device: how often it failed, when it is tried again, and since when the
-- prepared file waits for the device (or was last fetched).

ALTER TABLE offline_download ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE offline_download ADD COLUMN retry_at INTEGER;
ALTER TABLE offline_download ADD COLUMN ready_at INTEGER;
UPDATE offline_download SET ready_at = updated_at WHERE state = 'ready';

-- What failed before the server counted its tries gets them now.
UPDATE offline_download SET state = 'waiting_for_server', prepared_key = NULL, error = NULL WHERE state = 'failed';

-- Episodes a person took off a device although a rule wants them there: they stay away.
CREATE TABLE offline_skip (
    rule_id  INTEGER NOT NULL REFERENCES offline_rule(id) ON DELETE CASCADE,
    item_id  INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    PRIMARY KEY (rule_id, item_id)
) STRICT, WITHOUT ROWID;
