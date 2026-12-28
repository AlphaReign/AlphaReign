-- Preparing a download for a device: how often it failed, and when it is tried again.

ALTER TABLE offline_download ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE offline_download ADD COLUMN retry_at INTEGER;

-- What failed before the server counted its tries gets them now.
UPDATE offline_download SET state = 'waiting_for_server', prepared_key = NULL, error = NULL WHERE state = 'failed';
