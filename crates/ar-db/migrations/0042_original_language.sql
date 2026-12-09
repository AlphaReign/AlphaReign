-- The language a title was made in, as TMDB's code such as 'en' or 'ja'. A release that says
-- it is in another language is not taken unless that language is asked for.
ALTER TABLE title ADD COLUMN original_language TEXT;
-- Titles that are here already get theirs at the next refresh.
UPDATE title SET refreshed_at = 0 WHERE kind IN ('movie', 'series');
