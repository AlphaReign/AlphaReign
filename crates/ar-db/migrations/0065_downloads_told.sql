-- A rule keeps the person's choice of the original (0); without one its downloads are the kept versions.
ALTER TABLE offline_rule ADD COLUMN wanted_version INTEGER;
-- The name of the version a download is, as the device has it even when that is gone from the server.
ALTER TABLE offline_download ADD COLUMN version_name TEXT;

-- Downloads whose title is gone from the server. Their devices are told so, which is something else than
-- a library that was taken away from the person: for that the download itself stays and is looked at.
CREATE TABLE offline_withdrawn (
    download_id  INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    device_id    INTEGER REFERENCES device(id) ON DELETE CASCADE,
    device_key   TEXT NOT NULL,
    item_id      INTEGER NOT NULL,
    title_id     INTEGER NOT NULL,
    title_name   TEXT NOT NULL,
    library_id   INTEGER,
    reason       TEXT NOT NULL CHECK (reason IN ('title_removed', 'library_deleted')),
    at           INTEGER NOT NULL
) STRICT;
CREATE INDEX offline_withdrawn_device ON offline_withdrawn(user_id, device_key);

CREATE TRIGGER title_goes_with_downloads BEFORE DELETE ON title BEGIN
    INSERT OR IGNORE INTO offline_withdrawn
           (download_id, user_id, device_id, device_key, item_id, title_id, title_name, library_id, reason, at)
    SELECT o.id, o.user_id, o.device_id, o.device_key, o.item_id, OLD.id, OLD.name, OLD.library_id, 'title_removed',
           CAST(strftime('%s', 'now') AS INTEGER)
      FROM offline_download o WHERE o.title_id = OLD.id;
END;

-- An episode that is not one any more, while its series stays.
CREATE TRIGGER item_goes_with_downloads BEFORE DELETE ON item BEGIN
    INSERT OR IGNORE INTO offline_withdrawn
           (download_id, user_id, device_id, device_key, item_id, title_id, title_name, library_id, reason, at)
    SELECT o.id, o.user_id, o.device_id, o.device_key, o.item_id, t.id, t.name, t.library_id, 'title_removed',
           CAST(strftime('%s', 'now') AS INTEGER)
      FROM offline_download o JOIN title t ON t.id = o.title_id WHERE o.item_id = OLD.id;
END;

-- The titles of a library go first, then the library itself.
CREATE TRIGGER library_goes_with_downloads AFTER DELETE ON library BEGIN
    UPDATE offline_withdrawn SET reason = 'library_deleted' WHERE library_id = OLD.id;
END;
