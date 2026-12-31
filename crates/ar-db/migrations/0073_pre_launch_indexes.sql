-- Foreign-key and hot-query indexes for pre-0.2.0 tables.

CREATE INDEX IF NOT EXISTS offline_download_title ON offline_download(title_id);
CREATE INDEX IF NOT EXISTS offline_download_media_file ON offline_download(media_file_id);
CREATE INDEX IF NOT EXISTS offline_download_rule ON offline_download(rule_id);
CREATE INDEX IF NOT EXISTS offline_download_device ON offline_download(device_id);
CREATE INDEX IF NOT EXISTS offline_download_state_retry ON offline_download(state, retry_at);
CREATE INDEX IF NOT EXISTS offline_rule_device ON offline_rule(device_id);
CREATE INDEX IF NOT EXISTS offline_skip_item ON offline_skip(item_id);

CREATE INDEX IF NOT EXISTS way_that_played_file ON way_that_played(media_file_id);
CREATE INDEX IF NOT EXISTS play_title_started ON play(title_id, started_at);
CREATE INDEX IF NOT EXISTS play_device ON play(device_id);
CREATE INDEX IF NOT EXISTS media_version_profile ON media_version(profile_id);
CREATE INDEX IF NOT EXISTS file_case_rule ON file_case(rule_id);

CREATE INDEX IF NOT EXISTS title_library_sort ON title(library_id, sort_name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS title_library_newest ON title(library_id, newest_file);
