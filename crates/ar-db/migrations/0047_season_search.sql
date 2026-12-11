-- When a whole season was last searched for as one pack, so that the episode searches of a
-- season run the pack search once and not once each, and again at most once a day.
CREATE TABLE season_search (
    title_id    INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    season      INTEGER NOT NULL,
    searched_at INTEGER NOT NULL,
    -- NULL while the search runs; then when it ended.
    done_at     INTEGER,
    PRIMARY KEY (title_id, season)
);
