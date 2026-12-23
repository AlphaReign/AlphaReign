-- A request for some episodes of a series, chosen one by one, beside the ones for whole seasons.
ALTER TABLE request ADD COLUMN only_items INTEGER NOT NULL DEFAULT 0;
-- When the person chose this item by hand; only what they watched after that counts for it. NULL:
-- the request came to it by itself.
ALTER TABLE request_item ADD COLUMN picked_at INTEGER;
