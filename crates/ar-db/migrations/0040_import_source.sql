-- Other apps AlphaReign brings titles in from: Sonarr, Radarr and Shoko. AlphaReign only reads
-- from them. The report of each import is the result of its job.
CREATE TABLE import_source (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('sonarr', 'radarr', 'shoko')),
    name        TEXT NOT NULL COLLATE NOCASE,
    url         TEXT NOT NULL,
    api_key     TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    UNIQUE (kind, name)
) STRICT;
