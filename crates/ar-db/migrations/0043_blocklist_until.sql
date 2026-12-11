-- A release on the blocklist for a while, or for good, and whether it is a torrent or a Usenet
-- post, so the list can be cleared by kind.
ALTER TABLE blocklist ADD COLUMN until INTEGER;          -- NULL: for good
ALTER TABLE blocklist ADD COLUMN protocol TEXT;
UPDATE blocklist SET protocol = (SELECT r.protocol FROM release r WHERE r.guid = blocklist.guid LIMIT 1);
