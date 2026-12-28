-- Preparing a download for a device: how often it failed, when it is tried again, and since when the
-- prepared file waits for the device (or was last fetched).

ALTER TABLE offline_download ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE offline_download ADD COLUMN retry_at INTEGER;
ALTER TABLE offline_download ADD COLUMN ready_at INTEGER;
UPDATE offline_download SET ready_at = updated_at WHERE state = 'ready';

-- What failed before the server counted its tries gets them now.
UPDATE offline_download SET state = 'waiting_for_server', prepared_key = NULL, error = NULL WHERE state = 'failed';
