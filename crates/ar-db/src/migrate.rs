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
    (76, include_str!("../migrations/0076_kept_file.sql")),
    (77, include_str!("../migrations/0077_pack_for_dub.sql")),
    (78, include_str!("../migrations/0078_night_limits.sql")),
    (79, include_str!("../migrations/0079_takeover.sql")),
    (80, include_str!("../migrations/0080_takeover_list.sql")),
    (81, include_str!("../migrations/0081_night_places.sql")),
    (82, include_str!("../migrations/0082_takeover_go.sql")),
    (83, include_str!("../migrations/0083_takeover_press.sql")),
    (84, include_str!("../migrations/0084_old_folders.sql")),
];

pub fn latest_version() -> i64 {
    MIGRATIONS.last().map(|m| m.0).unwrap_or(0)
}

/// Copy the database to `<name>.vN.bak`. When that copy is there already, because an earlier
/// upgrade failed or an older database was put back, it stays and the new one is `<name>.vN.2.bak`:
/// the first and the latest are kept, so a start that fails over and over does not fill the disk.
pub(crate) fn keep_copy(conn: &Connection, path: &Path, current: i64) -> DbResult<PathBuf> {
    let first = path.with_extension(format!("v{current}.bak"));
    let backup = if first.exists() { path.with_extension(format!("v{current}.2.bak")) } else { first };
    // SQLite does not write over a file. A copy cut off half-way never gets the name of a whole one.
    let partial = path.with_extension(format!("v{current}.bak.part"));
    if partial.exists() {
        std::fs::remove_file(&partial)?;
    }
    crate::vacuum_closed(conn, &partial)?;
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

    /// Every table, column and index, as it says it itself.
    fn shape(conn: &Connection) -> Vec<(String, String)> {
        let mut stmt = conn
            .prepare(
                "SELECT m.type || ' ' || m.name,
                        coalesce((SELECT group_concat(format('%s %s %s %s %s', c.name, c.type, c.[notnull], c.pk, c.dflt_value))
                                    FROM pragma_table_xinfo(m.name) c), '')
                   FROM sqlite_master m ORDER BY 1",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn a_database_of_version_81_with_data_comes_to_the_takeover_and_loses_nothing() {
        let dir = std::env::temp_dir().join(format!("ar-migrate-81-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("alphareign.db");
        let mut conn = Connection::open(&path).unwrap();
        for (_, sql) in MIGRATIONS.iter().filter(|m| m.0 <= 81) {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 81).unwrap();
        conn.execute_batch(
            "INSERT INTO library (id, name, kind, folder, retention, quality_profile_id, created_at)
                 SELECT 1, 'Films', 'movie', 'Films', 'keep', min(id), 1 FROM quality_profile;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'movie', 1, 'Made Up Film', 'made up film', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'on_disk', 1);
             INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES (1, 1, 1, 'Made Up Film.mkv', 7, 1);
             INSERT INTO hands_off_title (title_id, at) VALUES (1, 1);
             INSERT INTO hands_off_library (library_id, at) VALUES (1, 1);
             INSERT INTO takeover_run (id, state, sources, created_at, finished_at) VALUES (1, 'done', '{}', 1, 2);
             INSERT INTO takeover_list (id, state, created_at, finished_at, summary) VALUES (1, 'ready', 3, 4, '{}');
             INSERT INTO takeover_list_file (id, list_id, library, title_id, title, media_file_id, label, what, rule, why, bytes)
                 VALUES (1, 1, 'Films', 1, 'Made Up Film', 1, 'Made Up Film', 'stays', 'none', 'Because.', 7);
             INSERT INTO night_run (id, day, started_at, most, most_why) VALUES (1, '2026-01-01', 1, 3, 'room');
             INSERT INTO night_item (run_id, place, item_id, why, state, no_place) VALUES (1, 0, 1, 'quality', 'skipped', 1);
             INSERT INTO night_failed (run_id, item_id, download_id, release, why, at) VALUES (1, 1, 5, 'x', 'y', 1);",
        )
        .unwrap();
        let tables: Vec<String> = {
            let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        let rows = |conn: &Connection| -> Vec<(String, i64)> {
            let many =
                |table: &String| conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap();
            tables.iter().map(|table| (table.clone(), many(table))).collect()
        };
        let before = rows(&conn);
        run(&mut conn, &path).unwrap();
        assert_eq!(rows(&conn), before);
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, latest_version());
        assert!(dir.join("alphareign.v81.bak").is_file());
        let left: (i64, String, Option<String>, Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT n.most, f.path, l.apps, x.item_id, r.people
                   FROM night_run n, media_file f, takeover_list l, takeover_list_file x, takeover_run r",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(left, (3, "Made Up Film.mkv".into(), None, None, None));
        // It is still left alone, and the new tables can be written to.
        conn.execute_batch(
            "INSERT INTO takeover_go (id, list_id, state, created_at) SELECT 1, id, 'done', 5 FROM takeover_list;
             INSERT INTO takeover_go_title (go_id, title_id, library_id, title, state, changed_at)
                 SELECT 1, h.item_id, 1, 'Made Up Film', 'waits', 5 FROM hands_off h;",
        )
        .unwrap();

        // A new database is the same as one that came from there.
        let new = dir.join("new.db");
        let mut fresh = Connection::open(&new).unwrap();
        run(&mut fresh, &new).unwrap();
        assert_eq!(shape(&conn), shape(&fresh));
        drop((conn, fresh));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_go_of_version_82_goes_on_in_83_and_the_way_back_is_the_copy() {
        let dir = std::env::temp_dir().join(format!("ar-migrate-82-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("alphareign.db");
        let mut conn = Connection::open(&path).unwrap();
        for (_, sql) in MIGRATIONS.iter().filter(|m| m.0 <= 82) {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 82).unwrap();
        conn.execute_batch(
            "INSERT INTO takeover_list (id, state, created_at, finished_at, summary) VALUES (1, 'ready', 3, 4, '{}');
             INSERT INTO takeover_go (id, list_id, state, why, created_at) VALUES (1, 1, 'going', 'Radarr does not answer.', 5);
             INSERT INTO blocklist (guid, release_title, reason, at) VALUES ('g', 'Made.Up.Film', 'no peer answered', 6);",
        )
        .unwrap();
        let go = "SELECT state || ' ' || why || ' ' || created_at FROM takeover_go";
        let was: String = conn.query_row(go, [], |r| r.get(0)).unwrap();
        run(&mut conn, &path).unwrap();
        assert_eq!(conn.query_row::<String, _, _>(go, [], |r| r.get(0)).unwrap(), was);
        let (waits, presses): (Option<String>, i64) = conn
            .query_row("SELECT waits_for, (SELECT count(*) FROM takeover_press) FROM takeover_go", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((waits, presses), (None, 0));
        conn.execute("INSERT INTO takeover_press (id, what, answer, at) VALUES ('made-up-1', '[]', '{}', 1)", [])
            .unwrap();
        assert!(
            conn.execute("INSERT INTO takeover_press (id, what, answer, at) VALUES ('made-up-1', '', '', 1)", [])
                .is_err()
        );
        // What failed before rests by its guid, as it did.
        let failed = "SELECT count(*) FROM blocklist WHERE guid = 'g' AND torrent_key IS NULL AND info_hash IS NULL";
        assert_eq!(conn.query_row::<i64, _, _>(failed, [], |r| r.get(0)).unwrap(), 1);
        // Files that change their names together: a step goes with its work.
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             INSERT INTO file_move (id, at) VALUES (1, 1);
             INSERT INTO library (id, name, kind, folder, retention, quality_profile_id, created_at)
             SELECT 1, 'Films', 'movie', 'Films', 'keep', id, 1 FROM quality_profile LIMIT 1;
             INSERT INTO file_move_step (move_id, from_library, path, library_id, becomes) VALUES (1, 1, 'a', 1, 'b'), (1, NULL, '/c', 1, 'd');
             DELETE FROM file_move;",
        )
        .unwrap();
        assert_eq!(conn.query_row::<i64, _, _>("SELECT count(*) FROM file_move_step", [], |r| r.get(0)).unwrap(), 0);
        drop(conn);

        // Back: the copy is the database of before, with the Go in it, and it can go up again.
        std::fs::rename(dir.join("alphareign.v82.bak"), &path).unwrap();
        let mut conn = Connection::open(&path).unwrap();
        assert_eq!(conn.query_row::<i64, _, _>("PRAGMA user_version", [], |r| r.get(0)).unwrap(), 82);
        assert_eq!(conn.query_row::<String, _, _>(go, [], |r| r.get(0)).unwrap(), was);
        run(&mut conn, &path).unwrap();
        assert_eq!(conn.query_row::<String, _, _>(go, [], |r| r.get(0)).unwrap(), was);
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_an_import_made_in_83_is_known_in_84() {
        let dir = std::env::temp_dir().join(format!("ar-migrate-83-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("alphareign.db");
        let mut conn = Connection::open(&path).unwrap();
        for (_, sql) in MIGRATIONS.iter().filter(|m| m.0 <= 83) {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 83).unwrap();
        // One library the import made, and one that was here and got files too.
        conn.execute_batch(
            r#"INSERT INTO library (id, name, kind, folder, retention, quality_profile_id, created_at)
                 SELECT n.column1, n.column2, 'movie', n.column2, 'keep', min(p.id), 1
                   FROM (VALUES (1, 'Old'), (2, 'Films')) n, quality_profile p GROUP BY n.column1;
               INSERT INTO hands_off_library (library_id, at) VALUES (1, 5), (2, 5);
               INSERT INTO takeover_run (id, state, sources, created_at, finished_at) VALUES (1, 'done', '{}', 1, 2);
               INSERT INTO takeover_line (run_id, part, plan, label, data, result, note) VALUES
                 (1, 'library', 'take', 'Old', '{"library":{"folder":"Old"}}', 'done', NULL),
                 (1, 'library', 'here', 'Films', '{"library":{"folder":"Films"}}', NULL, NULL);
               INSERT INTO takeover_list (id, state, created_at, finished_at, summary) VALUES (1, 'ready', 3, 4, '{}');
               INSERT INTO takeover_list_title (list_id, title_id, library_id, title) VALUES (1, 9, 1, 'Made Up Film');"#,
        )
        .unwrap();
        run(&mut conn, &path).unwrap();
        let made: Vec<(i64, bool)> = conn
            .prepare("SELECT library_id, made FROM hands_off_library ORDER BY 1")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(made, [(1, true), (2, false)]);
        // A list from before sends nothing to another library.
        let into: (String, Option<i64>) = conn
            .query_row("SELECT l.into_libraries, t.into_library FROM takeover_list l, takeover_list_title t", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(into, ("{}".into(), None));
        drop(conn);
        let back = Connection::open(dir.join("alphareign.v83.bak")).unwrap();
        assert_eq!(back.query_row::<i64, _, _>("PRAGMA user_version", [], |r| r.get(0)).unwrap(), 83);
        drop(back);
        let _ = std::fs::remove_dir_all(dir);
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
}
