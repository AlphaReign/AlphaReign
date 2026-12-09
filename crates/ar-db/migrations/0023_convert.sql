-- How a library converts the videos that come in, as JSON. NULL means it does not.
ALTER TABLE library ADD COLUMN convert TEXT;
-- When a file was last looked at for conversion, so it is not looked at again and again.
ALTER TABLE media_file ADD COLUMN converted_at INTEGER;
