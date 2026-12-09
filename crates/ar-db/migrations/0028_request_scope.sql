-- What a series request asks for. `seasons` is a JSON list of season numbers, NULL for all.
-- `from_date` leaves out the episodes that aired before that day. Specials are season 0.
ALTER TABLE request ADD COLUMN seasons TEXT;
ALTER TABLE request ADD COLUMN from_date TEXT;
ALTER TABLE request ADD COLUMN specials INTEGER NOT NULL DEFAULT 0;
