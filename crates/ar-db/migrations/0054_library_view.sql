-- Libraries a person leaves out of "All libraries" and of the home: still theirs to open, only not
-- mixed in with the rest (a grown-up keeping the children's library apart). Set in My settings, or
-- by an admin on the Users screen.
CREATE TABLE library_hidden (
    user_id     INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    library_id  INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, library_id)
) STRICT;
