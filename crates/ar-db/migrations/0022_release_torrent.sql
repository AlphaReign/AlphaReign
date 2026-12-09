-- The .torrent file of a release, when AlphaReign had to fetch it itself with the site's sign-in.
ALTER TABLE release ADD COLUMN torrent BLOB;
