//! Numbered migrations, applied in order at start-up.
//!
//! The schema version is SQLite's `user_version`. A database newer than this
//! build is refused, and the file is copied aside before any migration runs.

use std::path::Path;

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
];

pub fn latest_version() -> i64 {
    MIGRATIONS.last().map(|m| m.0).unwrap_or(0)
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
        let backup = path.with_extension(format!("v{current}.bak"));
        conn.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])?;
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
