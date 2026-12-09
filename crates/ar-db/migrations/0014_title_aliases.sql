-- Other names a title goes by: the name in another country or script. A release is matched
-- against these too, so "Sousou no Frieren - 12" is found for "Frieren: Beyond Journey's End".
CREATE TABLE title_alias (
    title_id  INTEGER NOT NULL REFERENCES title(id) ON DELETE CASCADE,
    name      TEXT NOT NULL,
    PRIMARY KEY (title_id, name)
) STRICT;
