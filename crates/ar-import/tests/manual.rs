//! Files copied into a title's folder by hand: the guesses, and the import of the choices.

use std::fs::File;
use std::path::{Path, PathBuf};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_import::Importer;
use ar_import::manual::{ManualChoice, ManualFile};
use ar_jobs::Jobs;
use ar_lifecycle::Lifecycle;

const MB: u64 = 1024 * 1024;

struct World {
    db: Db,
    importer: Importer,
    library_root: PathBuf,
}

/// A sparse stand-in for a video: the size counts, the content does not.
fn file(path: &Path, bytes: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().set_len(bytes).unwrap();
}

/// A made-up check: a file whose name says "broken" cannot be read.
fn check_by_name() -> ar_import::facts::CheckVideo {
    std::sync::Arc::new(|path: PathBuf| {
        Box::pin(async move {
            if path.to_string_lossy().contains("broken") {
                ar_import::facts::VideoCheck::Unreadable("Invalid data found when processing input".into())
            } else {
                ar_import::facts::VideoCheck::Readable
            }
        })
    })
}

/// A made-up facts reader: every readable file is a 1080p picture.
fn reader_1080p() -> ar_import::facts::ReadFacts {
    std::sync::Arc::new(|path: PathBuf| {
        Box::pin(async move {
            (!path.to_string_lossy().contains("broken")).then(|| ar_import::facts::FileFacts {
                width: Some(1920),
                height: Some(1080),
                video_codec: Some("h264".into()),
                ..Default::default()
            })
        })
    })
}

/// A library of `kind` with one title, `name (year)`, of `kind` "series" or "movie".
fn world(library_kind: &str, title_kind: &str, name: &str, year: i64) -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    let importer = Importer::new(db.clone(), jobs, catalog.clone(), lifecycle)
        .with_video_check(check_by_name())
        .with_facts_reader(reader_1080p());
    let library = catalog.create_library("Shows", library_kind, "keep", 1).unwrap();
    let library_root = catalog.library_path(&library);
    db.write()
        .execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES (?1, ?2, ?3, ?3, ?4, 1)",
            params![title_kind, library.id, name, year],
        )
        .unwrap();
    World { db, importer, library_root }
}

/// An episode of title 1: its item id.
fn episode(w: &World, season: i64, number: i64, name: Option<&str>, state: &str) -> i64 {
    let conn = w.db.write();
    conn.execute(
        "INSERT INTO item (title_id, kind, season_number, episode_number, name, state, state_changed_at)
         VALUES (1, 'episode', ?1, ?2, ?3, ?4, ?5)",
        params![season, number, name, state, now()],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn guess_of<'a>(files: &'a [ManualFile], name: &str) -> &'a ManualFile {
    files.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("{name} is not listed: {files:#?}"))
}

fn state_of(w: &World, item: i64) -> String {
    w.db.read().unwrap().query_row("SELECT state FROM item WHERE id = ?1", [item], |r| r.get(0)).unwrap()
}

fn choice(path: &str, items: &[i64], replace: bool) -> ManualChoice {
    ManualChoice { path: path.to_string(), item_ids: items.to_vec(), replace }
}

#[tokio::test(flavor = "multi_thread")]
async fn files_copied_into_a_series_folder_are_guessed_and_imported_as_chosen() {
    let w = world("series", "series", "Made Up Show", 2019);
    let long = "Ein sehr langer Titel über alles, ".repeat(9);
    let e1 = episode(&w, 1, 1, Some(&long), "wanted");
    let e2 = episode(&w, 1, 2, None, "wanted");
    let e3 = episode(&w, 1, 3, None, "wanted");
    let e4 = episode(&w, 1, 4, None, "on_disk");
    let e5 = episode(&w, 1, 5, None, "wanted");
    let e6 = episode(&w, 1, 6, None, "wanted");
    let s2e5 = episode(&w, 2, 5, None, "wanted");
    let special = episode(&w, 0, 1, None, "not_on_disk");
    let downloading = episode(&w, 2, 6, None, "downloading");
    let series = w.library_root.join("Made Up Show (2019)");
    // Episode 4 has a file AlphaReign knows: it is not listed.
    file(&series.join("Season 01/Made Up Show (2019) - S01E04 HDTV-720p.mkv"), 40 * MB);
    w.db.write()
        .execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at)
             VALUES (?1, 1, 'Made Up Show (2019)/Season 01/Made Up Show (2019) - S01E04 HDTV-720p.mkv', ?2, 'HDTV-720p', 1)",
            params![e4, (40 * MB) as i64],
        )
        .unwrap();
    w.db.write()
        .execute(
            "INSERT INTO download (item_id, protocol, name, state, created_at) VALUES (?1, 'torrent', 'Made.Up.Show.S02E06', 'downloading', 1)",
            [downloading],
        )
        .unwrap();
    let incoming = series.join("incoming");
    file(&incoming.join("Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv"), 40 * MB);
    std::fs::write(incoming.join("Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.en.srt"), "1\n").unwrap();
    file(&incoming.join("Made.Up.Show.S01E02E03.1080p.WEB-DL.x264-GRP.mkv"), 40 * MB);
    file(&incoming.join("Made.Up.Show.S00E01.Behind.The.Scenes.1080p.mkv"), 40 * MB);
    file(&incoming.join("Season 2/05.mkv"), 40 * MB);
    file(&incoming.join("Made.Up.Show.S03E14.1080p.mkv"), 40 * MB);
    file(&incoming.join("Made.Up.Show.S01E04.1080p.BluRay.mkv"), 40 * MB);
    file(&incoming.join("zz holiday clip a.mkv"), 40 * MB);
    file(&incoming.join("zz holiday clip b.mkv"), 40 * MB);
    file(&incoming.join("broken copy.mkv"), 40 * MB);
    file(&incoming.join("Made.Up.Show.S02E06.mkv"), 40 * MB);
    file(&incoming.join("thumb.mkv"), 1024);

    let scan = w.importer.manual_scan(1).await.unwrap();
    assert!(scan.folder.ends_with("Made Up Show (2019)"), "{}", scan.folder);
    let files = &scan.files;
    assert_eq!(files.len(), 10, "the known file and the tiny one are left out: {files:#?}");
    let first = guess_of(files, "incoming/Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv");
    assert_eq!((first.guess.clone(), first.how, first.subtitles), (vec![e1], "name", 1));
    assert_eq!(first.quality.as_deref(), Some("WEB-1080p"));
    assert_eq!(guess_of(files, "incoming/Made.Up.Show.S01E02E03.1080p.WEB-DL.x264-GRP.mkv").guess, vec![e2, e3]);
    assert_eq!(guess_of(files, "incoming/Made.Up.Show.S00E01.Behind.The.Scenes.1080p.mkv").guess, vec![special]);
    let folder = guess_of(files, "incoming/Season 2/05.mkv");
    assert_eq!((folder.guess.clone(), folder.how), (vec![s2e5], "folder"));
    let missing = guess_of(files, "incoming/Made.Up.Show.S03E14.1080p.mkv");
    assert!(missing.guess.is_empty() && missing.note.as_deref().is_some_and(|n| n.contains("S03E14")));
    assert_eq!(guess_of(files, "incoming/Made.Up.Show.S01E04.1080p.BluRay.mkv").guess, vec![e4]);
    // Names that say nothing take the next episodes in line that have no file.
    let a = guess_of(files, "incoming/zz holiday clip a.mkv");
    let b = guess_of(files, "incoming/zz holiday clip b.mkv");
    assert_eq!((a.guess.clone(), a.how, b.guess.clone()), (vec![e5], "order", vec![e6]));
    let broken = guess_of(files, "incoming/broken copy.mkv");
    assert!(broken.unreadable.is_some() && broken.guess.is_empty());

    let path = |name: &str| format!("Made Up Show (2019)/incoming/{name}");
    let choices = vec![
        choice(&path("Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv"), &[e1], false),
        choice(&path("Made.Up.Show.S01E02E03.1080p.WEB-DL.x264-GRP.mkv"), &[e2, e3], false),
        choice(&path("Made.Up.Show.S00E01.Behind.The.Scenes.1080p.mkv"), &[special], false),
        // Episode 4 has a file: kept the first time, replaced the second.
        choice(&path("Made.Up.Show.S01E04.1080p.BluRay.mkv"), &[e4], false),
        choice(&path("broken copy.mkv"), &[e5], false),
        choice(&path("zz holiday clip a.mkv"), &[e2], false),
        choice(&path("Made.Up.Show.S02E06.mkv"), &[downloading], false),
    ];
    let outcomes = w.importer.manual_import(1, &choices, false, None).await.unwrap();
    let by_path = |name: &str| outcomes.iter().find(|o| o.path == path(name)).unwrap();
    let placed = by_path("Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv");
    assert!(placed.imported, "{}", placed.message);
    let placed_as = placed.placed_as.clone().unwrap();
    assert!(placed_as.starts_with("Made Up Show (2019)/Season 01/Made Up Show (2019) - S01E01 - Ein sehr langer"));
    assert!(
        placed_as.ends_with(" WEB-1080p.mkv")
            && placed_as.rsplit('/').next().unwrap().len() <= ar_import::MAX_NAME_BYTES
    );
    assert!(w.library_root.join(&placed_as).is_file());
    assert!(w.library_root.join(placed_as.replace(".mkv", ".en.srt")).is_file(), "the subtitle went along");
    assert!(!w.library_root.join(path("Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv")).exists());
    assert_eq!(
        by_path("Made.Up.Show.S01E02E03.1080p.WEB-DL.x264-GRP.mkv").placed_as.as_deref(),
        Some("Made Up Show (2019)/Season 01/Made Up Show (2019) - S01E02-E03 WEB-1080p.mkv")
    );
    assert_eq!(
        by_path("Made.Up.Show.S00E01.Behind.The.Scenes.1080p.mkv").placed_as.as_deref(),
        Some("Made Up Show (2019)/Season 00/Made Up Show (2019) - S00E01 HDTV-1080p.mkv")
    );
    let kept = by_path("Made.Up.Show.S01E04.1080p.BluRay.mkv");
    assert!(!kept.imported && kept.message.contains("has a file already"), "{}", kept.message);
    let unreadable = by_path("broken copy.mkv");
    assert!(!unreadable.imported && unreadable.message.contains("cannot be read"), "{}", unreadable.message);
    let twice = by_path("zz holiday clip a.mkv");
    assert!(!twice.imported && twice.message.contains("Another file in this import"), "{}", twice.message);
    let waiting = by_path("Made.Up.Show.S02E06.mkv");
    assert!(!waiting.imported && waiting.message.contains("download on its way"), "{}", waiting.message);
    assert_eq!([e1, e2, e3, special].map(|e| state_of(&w, e)), ["on_disk", "on_disk", "on_disk", "on_disk"]);
    assert_eq!(state_of(&w, e5), "wanted");

    // Now with the choices to replace and to stop the download.
    let again = vec![
        choice(&path("Made.Up.Show.S01E04.1080p.BluRay.mkv"), &[e4], true),
        choice(&path("Made.Up.Show.S02E06.mkv"), &[downloading], false),
    ];
    let outcomes = w.importer.manual_import(1, &again, true, None).await.unwrap();
    assert!(outcomes.iter().all(|o| o.imported), "{outcomes:#?}");
    assert_eq!(outcomes[1].stop_downloads.len(), 1);
    assert_eq!(state_of(&w, downloading), "on_disk");
    // The replaced file is kept aside, never deleted.
    let aside = w
        .library_root
        .join(ar_import::REPLACED_FOLDER)
        .join(ar_import::manual::day_name(now()))
        .join("Made Up Show (2019)/Season 01/Made Up Show (2019) - S01E04 HDTV-720p.mkv");
    assert!(aside.is_file(), "the replaced file is kept at {}", aside.display());
    let live: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT count(*) FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL", [e4], |r| r.get(0))
            .unwrap();
    assert_eq!(live, 1);
    // What was imported or set aside is no longer listed.
    let left: Vec<String> = w.importer.manual_scan(1).await.unwrap().files.into_iter().map(|f| f.name).collect();
    assert_eq!(left.len(), 5, "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn anime_files_are_guessed_by_later_season_names_and_numbers_in_brackets() {
    let w = world("anime", "series", "Made Up Show", 2015);
    w.db.write().execute("INSERT INTO title_alias (title_id, name) VALUES (1, 'Made Up Show II')", []).unwrap();
    let mut ids = std::collections::HashMap::new();
    for season in 1..=3 {
        for number in 1..=13 {
            let id = episode(&w, season, number, None, "wanted");
            w.db.write()
                .execute("UPDATE item SET absolute_number = ?1 WHERE id = ?2", [(season - 1) * 13 + number, id])
                .unwrap();
            ids.insert((season, number), id);
        }
    }
    let series = w.library_root.join("Made Up Show (2015)");
    // The second season's batch, "1 - 13", copied as a folder.
    for number in 1..=13 {
        file(
            &series.join(format!(
                "[Group] Made Up Show II 1 - 13 [BD 1080p]/[Group] Made Up Show II - {number:02} (BD 1080p).mkv"
            )),
            40 * MB,
        );
    }
    // A group that counts the third season as its own season 1, the number from the first in brackets.
    file(&series.join("[Group] Made Up Show 03 S01 (29) (WEB-DL 1280x720 x264 AAC).mkv"), 40 * MB);
    // The first episode by its number from the first.
    file(&series.join("[Other] Made Up Show - 01 [1080p].mkv"), 40 * MB);
    let files = w.importer.manual_scan(1).await.unwrap().files;
    let batch_13 = guess_of(
        files.as_slice(),
        "[Group] Made Up Show II 1 - 13 [BD 1080p]/[Group] Made Up Show II - 13 (BD 1080p).mkv",
    );
    assert_eq!(batch_13.guess, vec![ids[&(2, 13)]]);
    let bracketed = guess_of(files.as_slice(), "[Group] Made Up Show 03 S01 (29) (WEB-DL 1280x720 x264 AAC).mkv");
    assert_eq!((bracketed.guess.clone(), bracketed.how), (vec![ids[&(3, 3)]], "number"));
    assert_eq!(guess_of(files.as_slice(), "[Other] Made Up Show - 01 [1080p].mkv").guess, vec![ids[&(1, 1)]]);

    let path =
        "Made Up Show (2015)/[Group] Made Up Show II 1 - 13 [BD 1080p]/[Group] Made Up Show II - 13 (BD 1080p).mkv";
    let outcomes = w.importer.manual_import(1, &[choice(path, &[ids[&(2, 13)]], false)], false, None).await.unwrap();
    assert_eq!(
        outcomes[0].placed_as.as_deref(),
        Some("Made Up Show (2015)/Season 02/Made Up Show (2015) - S02E13 Bluray-1080p.mkv"),
        "{}",
        outcomes[0].message
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movie_file_copied_in_its_folder_is_named_and_recorded() {
    let w = world("movie", "movie", "Heat", 1995);
    let movie = {
        let conn = w.db.write();
        conn.execute("INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (1, 'movie', 'wanted', 1)", [])
            .unwrap();
        conn.last_insert_rowid()
    };
    file(&w.library_root.join("Heat (1995)/my copy of the film.mkv"), 900 * MB);
    let files = w.importer.manual_scan(1).await.unwrap().files;
    assert_eq!((files.len(), files[0].guess.clone()), (1, vec![movie]));
    let outcomes = w
        .importer
        .manual_import(1, &[choice("Heat (1995)/my copy of the film.mkv", &[movie], false)], false, None)
        .await
        .unwrap();
    assert_eq!(
        outcomes[0].placed_as.as_deref(),
        Some("Heat (1995)/Heat (1995) HDTV-1080p.mkv"),
        "{}",
        outcomes[0].message
    );
    assert_eq!(state_of(&w, movie), "on_disk");
    // A path outside the title's folder is refused.
    let outside =
        w.importer.manual_import(1, &[choice("../../etc/passwd", &[movie], true)], false, None).await.unwrap();
    assert!(!outside[0].imported);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_already_named_as_alphareign_names_it_stays_where_it_is() {
    let w = world("series", "series", "Made Up Show", 2019);
    let e1 = episode(&w, 1, 1, None, "wanted");
    let named = "Made Up Show (2019)/Season 01/Made Up Show (2019) - S01E01 WEB-1080p.mkv";
    file(&w.library_root.join(named), 40 * MB);
    let outcomes = w.importer.manual_import(1, &[choice(named, &[e1], false)], false, None).await.unwrap();
    assert_eq!(outcomes[0].placed_as.as_deref(), Some(named), "{}", outcomes[0].message);
    assert!(w.library_root.join(named).is_file(), "the file is still there");
}

#[test]
fn a_replaced_file_is_deleted_once_it_has_been_kept_for_thirty_days() {
    let root = std::env::temp_dir().join(format!("ar-replaced-{}", std::process::id()));
    let kept = root.join(ar_import::REPLACED_FOLDER);
    let day = 86_400;
    let now = 1_797_033_600 + 12 * 3600; // 2026-12-12, noon
    let old = kept.join(ar_import::manual::day_name(now - 31 * day)).join("Made Up Show (2019)/Season 01");
    let young = kept.join(ar_import::manual::day_name(now - 30 * day)).join("Made Up Show (2019)/Season 01");
    file(&old.join("Made Up Show (2019) - S01E04 HDTV-720p.mkv"), 1024);
    std::fs::write(old.join("Made Up Show (2019) - S01E04 HDTV-720p.en.srt"), "1\n").unwrap();
    file(&young.join("Made Up Show (2019) - S01E05 HDTV-720p.mkv"), 1024);
    // Not in a day folder: left alone.
    file(&kept.join("put here by hand.mkv"), 1024);
    // The file's own date says nothing: it is old, but was moved there yesterday.
    let fresh = kept.join(ar_import::manual::day_name(now - day)).join("old film.mkv");
    file(&fresh, 1024);
    File::options().write(true).open(&fresh).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();

    let removed = ar_import::manual::clear_replaced(&root, now);
    assert_eq!(removed.len(), 2, "{removed:?}");
    assert!(!old.exists() && !old.parent().unwrap().parent().unwrap().exists(), "its empty folders go too");
    assert!(young.join("Made Up Show (2019) - S01E05 HDTV-720p.mkv").is_file(), "30 days are not over for this one");
    assert!(kept.join("put here by hand.mkv").is_file() && fresh.is_file());
    // A day later the next one goes.
    assert_eq!(ar_import::manual::clear_replaced(&root, now + day).len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}
