-- The episodes on disk that a season pack is to bring a dub for (docs/nightly-search.md). The missing ones it also
-- brings wait for it by item.pack_download_id, as for every pack.
CREATE TABLE pack_item (
    download_id INTEGER NOT NULL REFERENCES download(id) ON DELETE CASCADE,
    item_id     INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    refused     TEXT,               -- why its file was not taken
    PRIMARY KEY (download_id, item_id)
);
CREATE INDEX IF NOT EXISTS pack_item_item ON pack_item(item_id);
