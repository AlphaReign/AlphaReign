-- Rules for files that are not wanted, and what became of the files they met (ar-rules). After the
-- update every rule is off.

CREATE TABLE file_rule (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL UNIQUE COLLATE NOCASE,
    ready_made   INTEGER NOT NULL DEFAULT 0,
    -- What is looked at, and the choice made for it: see ar_rules::Condition.
    condition    TEXT NOT NULL,
    value        TEXT NOT NULL DEFAULT '',
    action       TEXT NOT NULL CHECK (action IN ('mark', 'convert', 'replace')),
    -- What a file is converted with; none: the first profile.
    profile_id   INTEGER REFERENCES conversion_profile(id) ON DELETE SET NULL,
    libraries    TEXT NOT NULL DEFAULT '[]',     -- JSON list of ids, empty: all
    enabled      INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL
) STRICT;

INSERT INTO file_rule (name, ready_made, condition, value, action, profile_id, created_at) VALUES
    ('Dolby Vision 5', 1, 'dolby_vision_5', '', 'replace',
     (SELECT id FROM conversion_profile WHERE id = 1), CAST(strftime('%s', 'now') AS INTEGER)),
    ('Much too short', 1, 'too_short', '70', 'replace', NULL, CAST(strftime('%s', 'now') AS INTEGER));

-- A file a rule met, or one a person wants to keep whatever the rules say (kept).
CREATE TABLE file_case (
    id             INTEGER PRIMARY KEY,
    media_file_id  INTEGER NOT NULL UNIQUE REFERENCES media_file(id) ON DELETE CASCADE,
    item_id        INTEGER NOT NULL REFERENCES item(id) ON DELETE CASCADE,
    rule_id        INTEGER REFERENCES file_rule(id) ON DELETE SET NULL,
    rule_name      TEXT NOT NULL,
    -- marked, converting (a version is made), searching, downloading (another release comes),
    -- given_up (three others were no better), kept, solved
    state          TEXT NOT NULL CHECK (state IN
                     ('marked', 'converting', 'searching', 'downloading', 'given_up', 'kept', 'solved')),
    found          TEXT NOT NULL,           -- what the file is, in words
    note           TEXT,                    -- what happened last, in words
    since          INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    next_at        INTEGER,                 -- the next search
    searches       INTEGER NOT NULL DEFAULT 0,
    packs_at       INTEGER,                 -- when season packs were last searched for
    tries          INTEGER NOT NULL DEFAULT 0, -- releases that came and were no better
    download_id    INTEGER REFERENCES download(id) ON DELETE SET NULL,
    versioned_at   INTEGER,                 -- when a version of it was asked for
    -- The new file that was read to its end, and what was wrong with it (empty: nothing).
    proven_path    TEXT,
    proven_error   TEXT
) STRICT;
CREATE INDEX file_case_item ON file_case(item_id);
CREATE INDEX file_case_state ON file_case(state);
CREATE INDEX file_case_download ON file_case(download_id);

-- An entry a rule made: it holds for this item only, and for the release at every indexer, by its name
-- in small letters and digits.
ALTER TABLE blocklist ADD COLUMN rule_key TEXT;
-- A download that is to take the place of a file a rule met: 1 for one item, 2 for a season pack that is
-- for the episodes whose cases name it (file_case.download_id), and for no other.
ALTER TABLE download ADD COLUMN for_rule INTEGER NOT NULL DEFAULT 0;
-- A file that came by a download and was not looked at by the rules yet.
ALTER TABLE media_file ADD COLUMN unjudged INTEGER NOT NULL DEFAULT 0;
CREATE INDEX media_file_unjudged ON media_file(id) WHERE unjudged = 1;
-- The files of a title nobody wants the rules for.
ALTER TABLE title ADD COLUMN rules_off INTEGER NOT NULL DEFAULT 0;
-- A version a rule asked for: made also when no profile is chosen for the title.
ALTER TABLE media_version ADD COLUMN for_rule INTEGER NOT NULL DEFAULT 0;
