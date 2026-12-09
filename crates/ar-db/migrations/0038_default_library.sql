-- Several libraries can hold the same kind (Movies and Kids Movies). One of each kind is the
-- default: a request that names no library goes there.
ALTER TABLE library ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0;

-- The library that was made first is the default of its kind.
UPDATE library SET is_default = 1
 WHERE id IN (SELECT min(id) FROM library GROUP BY kind);

CREATE UNIQUE INDEX library_default ON library(kind) WHERE is_default = 1;
