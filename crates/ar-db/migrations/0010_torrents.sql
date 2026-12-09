-- Torrents. A torrent release has seeders; a torrent download is known by its info hash and,
-- after its files are in the library, goes on seeding until the seeding rules are met.
ALTER TABLE release ADD COLUMN seeders INTEGER;
ALTER TABLE download ADD COLUMN info_hash TEXT;
ALTER TABLE download ADD COLUMN uploaded_bytes INTEGER NOT NULL DEFAULT 0;
ALTER TABLE download ADD COLUMN seeding INTEGER NOT NULL DEFAULT 0;
