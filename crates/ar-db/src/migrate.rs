//! Numbered migrations, applied in order at start-up.
//!
//! The schema version is SQLite's `user_version`. A database newer than this
//! build is refused, and the file is copied aside before any migration runs.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::{DbError, DbResult};

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_foundation.sql")),
    (2, include_str!("../migrations/0002_movie_slice.sql")),
    (3, include_str!("../migrations/0003_series.sql")),
    (4, include_str!("../migrations/0004_profiles_and_formats.sql")),
    (5, include_str!("../migrations/0005_upgrades.sql")),
    (6, include_str!("../migrations/0006_media_server_names.sql")),
    (7, include_str!("../migrations/0007_season_packs.sql")),
    (8, include_str!("../migrations/0008_quality_levels.sql")),
    (9, include_str!("../migrations/0009_user_preferences.sql")),
    (10, include_str!("../migrations/0010_torrents.sql")),
    (11, include_str!("../migrations/0011_household.sql")),
    (12, include_str!("../migrations/0012_notifications.sql")),
    (13, include_str!("../migrations/0013_music.sql")),
    (14, include_str!("../migrations/0014_title_aliases.sql")),
    (15, include_str!("../migrations/0015_indexer_kinds.sql")),
    (16, include_str!("../migrations/0016_indexer_definitions.sql")),
    (17, include_str!("../migrations/0017_anidb.sql")),
    (18, include_str!("../migrations/0018_release_preferences.sql")),
    (19, include_str!("../migrations/0019_library_indexers_folders.sql")),
    (20, include_str!("../migrations/0020_by_season.sql")),
    (21, include_str!("../migrations/0021_anidb_viewed.sql")),
    (22, include_str!("../migrations/0022_release_torrent.sql")),
    (23, include_str!("../migrations/0023_convert.sql")),
    (24, include_str!("../migrations/0024_request_approval.sql")),
    (25, include_str!("../migrations/0025_alt_numbering.sql")),
    (26, include_str!("../migrations/0026_indexer_options.sql")),
    (27, include_str!("../migrations/0027_notices_problems.sql")),
    (28, include_str!("../migrations/0028_request_scope.sql")),
    (29, include_str!("../migrations/0029_release_info.sql")),
    (30, include_str!("../migrations/0030_forbidden.sql")),
    (31, include_str!("../migrations/0031_watchlist.sql")),
    (32, include_str!("../migrations/0032_anidb_gone.sql")),
    (33, include_str!("../migrations/0033_follow_artist.sql")),
    (34, include_str!("../migrations/0034_freeleech.sql")),
    (35, include_str!("../migrations/0035_subtitles.sql")),
    (36, include_str!("../migrations/0036_notification_kinds.sql")),
    (37, include_str!("../migrations/0037_by_hand.sql")),
    (38, include_str!("../migrations/0038_default_library.sql")),
    (39, include_str!("../migrations/0039_library_type_settings.sql")),
    (40, include_str!("../migrations/0040_import_source.sql")),
    (41, include_str!("../migrations/0041_anidb_series.sql")),
    (42, include_str!("../migrations/0042_original_language.sql")),
    (43, include_str!("../migrations/0043_blocklist_until.sql")),
    (44, include_str!("../migrations/0044_blocklist_cleanup.sql")),
    (45, include_str!("../migrations/0045_blocklist_cleanup_volumes.sql")),
    (46, include_str!("../migrations/0046_blocklist_cleanup_moments.sql")),
    (47, include_str!("../migrations/0047_season_search.sql")),
    (48, include_str!("../migrations/0048_blocklist_cleanup_misread_packs.sql")),
    (49, include_str!("../migrations/0049_title_quality_profile.sql")),
    (50, include_str!("../migrations/0050_media_file_quality_checked.sql")),
    (51, include_str!("../migrations/0051_packs_refused.sql")),
    (52, include_str!("../migrations/0052_streaming.sql")),
    (53, include_str!("../migrations/0053_devices.sql")),
    (54, include_str!("../migrations/0054_library_view.sql")),
    (55, include_str!("../migrations/0055_library_position.sql")),
    (56, include_str!("../migrations/0056_alias_source_and_second_viewing.sql")),
    (57, include_str!("../migrations/0057_details_plays_profiles.sql")),
    (58, include_str!("../migrations/0058_picked_episodes.sql")),
    (59, include_str!("../migrations/0059_avatars.sql")),
    (60, include_str!("../migrations/0060_child_profiles.sql")),
    (61, include_str!("../migrations/0061_offline_downloads.sql")),
    (62, include_str!("../migrations/0062_offline_tries.sql")),
    (63, include_str!("../migrations/0063_kept_versions.sql")),
    (64, include_str!("../migrations/0064_proven_versions.sql")),
    (65, include_str!("../migrations/0065_downloads_told.sql")),
    (66, include_str!("../migrations/0066_file_rules.sql")),
    (67, include_str!("../migrations/0067_shorter_releases.sql")),
    (68, include_str!("../migrations/0068_ways_that_played.sql")),
    (69, include_str!("../migrations/0069_marks_to_skip.sql")),
    (70, include_str!("../migrations/0070_previews.sql")),
    (71, include_str!("../migrations/0071_library_lists.sql")),
    (72, include_str!("../migrations/0072_reading_on.sql")),
    (73, include_str!("../migrations/0073_pre_launch_indexes.sql")),
    (74, include_str!("../migrations/0074_track_choices.sql")),
    (75, include_str!("../migrations/0075_nightly_search.sql")),
    (76, include_str!("../migrations/0076_night_go.sql")),
];

pub fn latest_version() -> i64 {
    MIGRATIONS.last().map(|m| m.0).unwrap_or(0)
}

/// Copy the database to `<name>.vN.bak`. When that copy is there already, because an earlier
/// upgrade failed or an older database was put back, it stays and the new one is `<name>.vN.2.bak`:
/// the first and the latest are kept, so a start that fails over and over does not fill the disk.
fn keep_copy(conn: &Connection, path: &Path, current: i64) -> DbResult<PathBuf> {
    let first = path.with_extension(format!("v{current}.bak"));
    let backup = if first.exists() { path.with_extension(format!("v{current}.2.bak")) } else { first };
    // SQLite does not write over a file. A copy cut off half-way never gets the name of a whole one.
    let partial = path.with_extension(format!("v{current}.bak.part"));
    if partial.exists() {
        std::fs::remove_file(&partial)?;
    }
    conn.execute("VACUUM INTO ?1", [partial.to_string_lossy().as_ref()])?;
    std::fs::rename(&partial, &backup)?;
    Ok(backup)
}

pub fn run(conn: &mut Connection, path: &Path) -> DbResult<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let latest = latest_version();
    if current > latest {
        return Err(DbError::TooNew { found: current, known: latest });
    }
    if current == latest {
        return Ok(());
    }

    // Keep a copy of an existing database before changing its schema.
    if current > 0 && path.exists() {
        let backup = keep_copy(conn, path, current)?;
        tracing::info!(backup = %backup.display(), "backed up database before migration");
    }

    // A migration may make a table again, and with foreign keys on, dropping the old table would
    // delete the rows that refer to it. So the checks are off while migrations run, and each
    // migration must leave no broken reference behind before it is committed.
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    let result = (|| -> DbResult<()> {
        for (version, sql) in MIGRATIONS.iter().filter(|m| m.0 > current) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            let broken: i64 = tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
            if broken > 0 {
                return Err(DbError::Migration { version: *version, broken });
            }
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
            tracing::info!(version, "applied database migration");
        }
        Ok(())
    })();
    conn.pragma_update(None, "foreign_keys", "ON")?;
    result
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    /// A database of the version before the newest, with one row to know it by.
    fn older(path: &Path, mark: &str) {
        let conn = Connection::open(path).unwrap();
        for (_, sql) in MIGRATIONS.iter().filter(|m| m.0 < latest_version()) {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", latest_version() - 1).unwrap();
        conn.execute("INSERT INTO setting (key, value, updated_at) VALUES ('mark', ?1, 0)", [mark]).unwrap();
    }

    fn mark(path: &Path) -> String {
        let conn = Connection::open(path).unwrap();
        conn.query_row("SELECT value FROM setting WHERE key = 'mark'", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn an_upgrade_after_a_failed_one_or_after_going_back_starts_and_keeps_both_copies() {
        let dir = std::env::temp_dir().join(format!("ar-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("alphareign.db");
        let before = latest_version() - 1;
        let first = dir.join(format!("alphareign.v{before}.bak"));
        let second = dir.join(format!("alphareign.v{before}.2.bak"));

        // Something in the database stops the migration (a column or index the newest one adds,
        // read from its text): each time the same answer, about the migration.
        let newest = MIGRATIONS.iter().find(|m| m.0 == latest_version()).unwrap().1;
        let (needle, block_sql, unblock_sql) = if let Some((table, column)) = newest
            .lines()
            .find_map(|l| l.strip_prefix("ALTER TABLE ")?.split_once(" ADD COLUMN "))
            .map(|(table, rest)| (table, rest.split_whitespace().next().unwrap()))
        {
            (
                column,
                format!("ALTER TABLE {table} ADD COLUMN {column} TEXT;"),
                format!("ALTER TABLE {table} DROP COLUMN {column};"),
            )
        } else {
            let index = newest
                .lines()
                .find_map(|l| l.strip_prefix("CREATE INDEX IF NOT EXISTS ")?.split_whitespace().next())
                .expect("the newest migration adds a column or index");
            (index, format!("CREATE TABLE {index} (x INTEGER);"), format!("DROP TABLE {index};"))
        };
        older(&path, "first");
        let mut conn = Connection::open(&path).unwrap();
        conn.execute_batch(&block_sql).unwrap();
        for _ in 0..3 {
            let error = run(&mut conn, &path).unwrap_err().to_string();
            assert!(error.contains(needle), "{error}");
        }
        assert_eq!(
            std::fs::read_dir(&dir)
                .unwrap()
                .filter(|e| e.as_ref().unwrap().path().to_string_lossy().ends_with(".bak"))
                .count(),
            2
        );
        conn.execute_batch(&unblock_sql).unwrap();
        run(&mut conn, &path).unwrap();
        drop(conn);
        assert_eq!(mark(&first), "first");

        // An older database is put back, used, and upgraded again.
        std::fs::remove_file(&path).unwrap();
        older(&path, "later");
        run(&mut Connection::open(&path).unwrap(), &path).unwrap();
        assert_eq!((mark(&first).as_str(), mark(&second).as_str(), mark(&path).as_str()), ("first", "later", "later"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn after_an_update_the_night_search_waits_for_go_where_there_are_files() {
        let state = |files: bool| -> Option<i64> {
            let mut conn = Connection::open_in_memory().unwrap();
            for (_, sql) in MIGRATIONS.iter().filter(|m| m.0 < 76) {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 75).unwrap();
            if files {
                conn.execute_batch(
                    "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'movie', 'A', 'a', 1);
                     INSERT INTO item (id, title_id, kind, state_changed_at) VALUES (1, 1, 'movie', 1);
                     INSERT INTO library (id, name, kind, folder, retention, quality_profile_id, created_at) SELECT 1, 'Films', 'movie', 'Films', 'keep', min(id), 1 FROM quality_profile;
                     INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (1, 1, 'a', 1, 1);",
                )
                .unwrap();
            }
            run(&mut conn, Path::new("/nowhere/alphareign.db")).unwrap();
            conn.query_row("SELECT max(go) FROM night_state", [], |r| r.get(0)).unwrap()
        };
        assert_eq!((state(true), state(false)), (Some(0), None));
    }
}
