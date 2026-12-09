-- Phase 4: upgrades. A download that replaces a file that is already on disk.
ALTER TABLE download ADD COLUMN is_upgrade INTEGER NOT NULL DEFAULT 0;
-- When an item was last searched for a better release.
ALTER TABLE item ADD COLUMN upgrade_checked_at INTEGER;
