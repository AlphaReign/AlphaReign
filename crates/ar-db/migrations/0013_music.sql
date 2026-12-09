-- Music. An artist is a title and each of the artist's albums is an item, so the item table
-- must allow the kind 'album'. SQLite cannot change a CHECK rule in place: the table is made
-- again. Foreign-key checks are off while migrations run, so the tables that refer to item
-- keep their rows. `external_id` holds what the metadata source calls the item: for an
-- album, its MusicBrainz release group.
CREATE TABLE item_new (
    id                INTEGER PRIMARY KEY,
    title_id          INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    kind              TEXT NOT NULL CHECK (kind IN ('movie', 'episode', 'album', 'track')),
    season_number     INTEGER,
    episode_number    INTEGER,
    absolute_number   INTEGER,
    name              TEXT,
    air_date          TEXT,
    state             TEXT NOT NULL DEFAULT 'not_on_disk' CHECK (state IN
                        ('not_on_disk', 'wanted', 'downloading', 'on_disk', 'watched', 'deleted', 'unavailable')),
    state_changed_at  INTEGER NOT NULL,
    state_detail      TEXT,
    runtime_minutes   INTEGER,
    upgrade_checked_at INTEGER,
    pack_download_id  INTEGER,
    external_id       TEXT
) STRICT;

INSERT INTO item_new (id, title_id, kind, season_number, episode_number, absolute_number, name, air_date, state,
                      state_changed_at, state_detail, runtime_minutes, upgrade_checked_at, pack_download_id)
SELECT id, title_id, kind, season_number, episode_number, absolute_number, name, air_date, state,
       state_changed_at, state_detail, runtime_minutes, upgrade_checked_at, pack_download_id
FROM item;

DROP TABLE item;
ALTER TABLE item_new RENAME TO item;

CREATE INDEX item_title ON item(title_id, season_number, episode_number);
CREATE INDEX item_state ON item(state);
CREATE UNIQUE INDEX item_episode ON item(title_id, season_number, episode_number) WHERE kind = 'episode';
CREATE UNIQUE INDEX item_album ON item(title_id, external_id) WHERE kind = 'album';
