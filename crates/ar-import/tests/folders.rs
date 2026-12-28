//! The folders a person has made for a title, to put files in over the network share.

use std::fs::File;
use std::path::{Path, PathBuf};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_import::folders::TitleFolders;
use ar_import::{ImportError, Importer};
use ar_jobs::Jobs;
use ar_lifecycle::{KEEP_MADE_FOLDERS_DAYS, Lifecycle};

const MB: u64 = 1024 * 1024;

struct World {
    db: Db,
    catalog: Catalog,
    lifecycle: Lifecycle,
    importer: Importer,
    root: PathBuf,
    library: i64,
}

fn file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().set_len(40 * MB).unwrap();
}

/// A library of `kind` with nothing in it. Every file in it can be read, as a 1080p picture.
fn world(kind: &str) -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    let importer = Importer::new(db.clone(), jobs, catalog.clone(), lifecycle.clone())
        .with_video_check(std::sync::Arc::new(|_| Box::pin(async { ar_import::facts::VideoCheck::Readable })))
        .with_facts_reader(std::sync::Arc::new(|_| {
            Box::pin(async {
                Some(ar_import::facts::FileFacts { width: Some(1920), height: Some(1080), ..Default::default() })
            })
        }));
    db.write().execute("INSERT INTO user (username, role, created_at) VALUES ('ana', 'admin', 1)", []).unwrap();
    let library = catalog.create_library("Shows", kind, "keep", 1).unwrap();
    let root = catalog.library_path(&library);
    World { db, catalog, lifecycle, importer, root, library: library.id }
}

fn title(w: &World, kind: &str, name: &str, year: i64) -> i64 {
    let conn = w.db.write();
    conn.execute(
        "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES (?1, ?2, ?3, ?3, ?4, 1)",
        params![kind, w.library, name, year],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn episode(w: &World, title: i64, season: i64, number: i64) -> i64 {
    let conn = w.db.write();
    conn.execute(
        "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at)
         VALUES (?1, 'episode', ?2, ?3, 'wanted', 1)",
        params![title, season, number],
    )
    .unwrap();
    conn.last_insert_rowid()
}

/// Put a file of `item` on disk at `path`, and in the records.
fn on_disk(w: &World, item: i64, path: &str) {
    let conn = w.db.write();
    conn.execute("UPDATE item SET state = 'on_disk' WHERE id = ?1", [item]).unwrap();
    conn.execute(
        "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at) VALUES (?1, ?2, ?3, ?4, 'WEB-1080p', 1)",
        params![item, w.library, path, (40 * MB) as i64],
    )
    .unwrap();
    drop(conn);
    file(&w.root.join(path));
}

fn paths(folders: &TitleFolders) -> Vec<&str> {
    folders.folders.iter().map(|f| f.path.as_str()).collect()
}

/// Every folder under `root`, sorted.
fn on_the_disk(root: &Path) -> Vec<String> {
    fn look(root: &Path, folder: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.path().is_dir() {
                out.push(entry.path().strip_prefix(root).unwrap().to_string_lossy().into_owned());
                look(root, &entry.path(), out);
            }
        }
    }
    let mut out = Vec::new();
    look(root, root, &mut out);
    out.sort();
    out
}

fn refusal(w: &World, title: i64) -> String {
    match w.importer.make_title_folders(title, None).unwrap_err() {
        ImportError::Refused(why) => why,
        other => panic!("{other}"),
    }
}

#[test]
fn a_series_gets_its_folder_and_one_for_each_season() {
    let w = world("series");
    let show = title(&w, "series", "Made: Up / Show?", 2019);
    for (season, number) in [(2, 1), (1, 1), (1, 2)] {
        episode(&w, show, season, number);
    }
    let before = w.importer.folders_of_title(show).unwrap();
    assert!(!before.complete && before.folders.iter().all(|f| !f.exists));
    assert!(on_the_disk(&w.root).is_empty(), "looking makes nothing");

    let (made, folders) = w.importer.make_title_folders(show, None).unwrap();
    assert_eq!((made, folders.complete), (3, true));
    // Characters Windows and macOS refuse come out as in the name of an imported file.
    let own = "Made - Up Show (2019)";
    assert_eq!(folders.path, format!("Shows/{own}"));
    assert_eq!(
        paths(&folders),
        [format!("Shows/{own}"), format!("Shows/{own}/Season 01"), format!("Shows/{own}/Season 02")]
    );
    assert_eq!(on_the_disk(&w.root), [own.to_string(), format!("{own}/Season 01"), format!("{own}/Season 02")]);
    assert_eq!(w.lifecycle.history(1).unwrap()[0].kind, "folders_made");

    // Again: nothing to do, and nothing said of it.
    assert_eq!(w.importer.make_title_folders(show, None).unwrap(), (0, folders));
    assert_eq!(w.lifecycle.history(10).unwrap().len(), 1);

    // Specials get a folder once the series has any; the rest stays.
    episode(&w, show, 0, 1);
    let (made, folders) = w.importer.make_title_folders(show, None).unwrap();
    assert_eq!(made, 1);
    assert_eq!(folders.folders.last().unwrap().path, format!("Shows/{own}/Season 00"));
}

#[test]
fn a_movie_and_a_library_without_season_folders_get_one_folder() {
    let w = world("movie");
    let film = title(&w, "movie", "Made Up Film", 2001);
    let (made, folders) = w.importer.make_title_folders(film, None).unwrap();
    assert_eq!((made, paths(&folders)), (1, vec!["Shows/Made Up Film (2001)"]));

    let w = world("series");
    w.catalog.set_season_folders(w.library, false).unwrap();
    let show = title(&w, "series", "Made Up Show", 2019);
    episode(&w, show, 1, 1);
    let (made, folders) = w.importer.make_title_folders(show, None).unwrap();
    assert_eq!((made, paths(&folders)), (1, vec!["Shows/Made Up Show (2019)"]));
}

#[test]
fn the_folder_a_series_has_already_is_used() {
    let w = world("series");
    let show = title(&w, "series", "Show: One", 2020);
    let first = episode(&w, show, 1, 1);
    episode(&w, show, 2, 1);
    on_disk(&w, first, "Show- One (2020)/Season 01/Show- One (2020) - S01E01 WEB-1080p.mkv");
    let (made, folders) = w.importer.make_title_folders(show, None).unwrap();
    assert_eq!((made, folders.path.as_str()), (1, "Shows/Show- One (2020)"));
    assert_eq!(
        on_the_disk(&w.root),
        ["Show- One (2020)", "Show- One (2020)/Season 01", "Show- One (2020)/Season 02"],
        "no second folder of the series"
    );
}

#[test]
fn a_name_never_leads_out_of_the_library() {
    let w = world("series");
    for name in ["../../outside", "/etc", "..", "..\\..\\outside", "."] {
        let show = title(&w, "series", name, 2020);
        w.importer.make_title_folders(show, None).unwrap();
    }
    let above = w.root.parent().unwrap();
    assert_eq!(std::fs::read_dir(above).unwrap().count(), 1, "only the library is there");
    assert!(on_the_disk(&w.root).iter().all(|folder| !folder.contains('/')), "{:?}", on_the_disk(&w.root));
}

#[test]
fn what_is_in_the_way_is_said_in_a_sentence() {
    let w = world("series");
    let show = title(&w, "series", "Made Up Show", 2019);
    let first = episode(&w, show, 1, 1);

    // A file has the name.
    File::create(w.root.join("Made Up Show (2019)")).unwrap();
    assert!(refusal(&w, show).contains("something else with that name is there"));
    std::fs::remove_file(w.root.join("Made Up Show (2019)")).unwrap();

    // Files are known, and the folder is empty: the disk is not connected.
    on_disk(&w, first, "Other (2019)/x.mkv");
    std::fs::remove_dir_all(w.root.join("Other (2019)")).unwrap();
    assert!(refusal(&w, show).contains("may not be connected"));
    assert!(on_the_disk(&w.root).is_empty());

    std::fs::remove_dir(&w.root).unwrap();
    let why = refusal(&w, show);
    assert!(why.contains("is not there"), "{why}");
    assert!(!w.root.exists(), "the library's folder is not made up");
}

#[cfg(unix)]
#[test]
fn a_library_that_cannot_be_written_in_is_said_in_a_sentence() {
    use std::os::unix::fs::PermissionsExt;
    let w = world("movie");
    let film = title(&w, "movie", "Made Up Film", 2001);
    std::fs::set_permissions(&w.root, std::fs::Permissions::from_mode(0o555)).unwrap();
    // The administrator of the machine may write everywhere: nothing to see then.
    if File::create(w.root.join("probe")).is_err() {
        let why = refusal(&w, film);
        assert!(why.contains("may not write in the library Shows"), "{why}");
        assert!(w.lifecycle.history(1).unwrap().is_empty());
    }
    std::fs::set_permissions(&w.root, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn the_group_may_write_in_a_folder_made_and_one_that_was_there_keeps_its_rights() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let w = world("series");
    let show = title(&w, "series", "Made Up Show", 2019);
    episode(&w, show, 1, 1);
    episode(&w, show, 2, 1);
    // As an import makes them.
    let own = w.root.join("Made Up Show (2019)");
    std::fs::create_dir_all(own.join("Season 01")).unwrap();
    std::fs::set_permissions(own.join("Season 01"), std::fs::Permissions::from_mode(0o755)).unwrap();
    w.importer.make_title_folders(show, None).unwrap();
    let old = std::fs::metadata(own.join("Season 01")).unwrap();
    let new = std::fs::metadata(own.join("Season 02")).unwrap();
    assert_eq!((new.uid(), new.gid()), (old.uid(), old.gid()));
    assert_eq!(new.mode() & 0o770, 0o770);
    assert_eq!(new.mode() & 0o002, 0, "not everybody");
    assert_eq!(old.mode() & 0o777, 0o755);
}

/// Another user of the same group puts a file in, as over a network share, and AlphaReign imports
/// it. It takes the rights to act as that user: the checks at GitHub have them, and must run it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_another_user_of_the_group_puts_in_is_imported() {
    use std::os::unix::fs::MetadataExt;
    use std::process::Command;
    let w = world("series");
    let show = title(&w, "series", "Made Up Show", 2019);
    let item = episode(&w, show, 1, 1);
    episode(&w, show, 2, 1);
    w.importer.make_title_folders(show, None).unwrap();
    let own = w.root.join("Made Up Show (2019)");
    let gid = std::fs::metadata(&own).unwrap().gid();
    let as_other = |gid: u32, path: &Path| {
        Command::new("sudo")
            .args(["-n", "setpriv", "--reuid=65534", &format!("--regid={gid}"), "--clear-groups"])
            .args(["truncate", "-s", "40M"])
            .arg(path)
            .output()
            .is_ok_and(|out| out.status.success())
    };
    if !Command::new("sudo").args(["-n", "true"]).output().is_ok_and(|out| out.status.success()) {
        assert!(std::env::var_os("GITHUB_ACTIONS").is_none(), "the checks at GitHub must be able to run this");
        eprintln!("left out: it takes sudo without a password");
        return;
    }
    let dropped = own.join("Season 01/some name.mkv");
    assert!(!as_other(65534, &dropped), "a user of no group of ours stays out");
    // In the wrong season's folder, which its name puts right.
    let second = own.join("Season 02/Made.Up.Show.S01E01.1080p.WEB-DL.mkv");
    assert!(as_other(gid, &dropped) && as_other(gid, &second), "a user of the group can put files in");
    assert_eq!(std::fs::metadata(&second).unwrap().uid(), 65534);

    let scan = w.importer.manual_scan(show).await.unwrap();
    assert_eq!(scan.files.len(), 2, "{scan:#?}");
    let choice = ar_import::manual::ManualChoice {
        path: "Made Up Show (2019)/Season 02/Made.Up.Show.S01E01.1080p.WEB-DL.mkv".into(),
        item_ids: vec![item],
        replace: false,
    };
    let outcomes = w.importer.manual_import(show, &[choice], false, None).await.unwrap();
    assert!(outcomes[0].imported, "{outcomes:#?}");
    assert!(!second.exists(), "moved out, not copied");
    assert!(w.root.join(outcomes[0].placed_as.as_ref().unwrap()).is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_folders_stay_through_a_scan_a_deleted_file_and_a_rename() {
    let w = world("series");
    let show = title(&w, "series", "Show: One", 2020);
    let first = episode(&w, show, 1, 1);
    episode(&w, show, 2, 1);
    let old = "Show- One (2020)";
    on_disk(&w, first, &format!("{old}/Season 01/Show- One (2020) - S01E01 WEB-1080p.mkv"));
    w.importer.make_title_folders(show, None).unwrap();

    let report = w.importer.scan_library(w.library).await.unwrap();
    assert_eq!((report.files, report.known, report.unmatched.len()), (1, 1, 0));
    assert!(w.importer.manual_scan(show).await.unwrap().files.is_empty());

    // The rename takes the whole folder along, and the clean-up after it leaves the empty one.
    let renamed = w.importer.rename_apply(show).unwrap();
    assert!(renamed.skipped.is_empty(), "{renamed:#?}");
    let new = "Show - One (2020)";
    let all = [new.to_string(), format!("{new}/Season 01"), format!("{new}/Season 02")];
    assert_eq!(on_the_disk(&w.root), all);
    assert!(w.importer.folders_of_title(show).unwrap().complete);

    // The only file goes: its season's folder stays too.
    w.lifecycle.remove_file(first, 1, false, false).unwrap();
    assert_eq!(on_the_disk(&w.root), all);

    // Long after, an emptied folder is tidied away as ever.
    let long_ago = now() - (KEEP_MADE_FOLDERS_DAYS + 1) * 86_400;
    w.db.write().execute("UPDATE history SET at = ?1 WHERE kind = 'folders_made'", [long_ago]).unwrap();
    on_disk(&w, first, &format!("{new}/Season 01/Show - One (2020) - S01E01 WEB-1080p.mkv"));
    w.lifecycle.remove_file(first, 1, false, false).unwrap();
    assert_eq!(on_the_disk(&w.root), [new.to_string(), format!("{new}/Season 02")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_new_name_without_files_the_old_folders_are_left_and_do_no_harm() {
    let w = world("series");
    let show = title(&w, "series", "Working Name", 2020);
    let first = episode(&w, show, 1, 1);
    w.importer.make_title_folders(show, None).unwrap();
    w.db.write().execute("UPDATE title SET name = 'Final Name' WHERE id = ?1", [show]).unwrap();
    assert!(w.importer.rename_apply(show).unwrap().done.is_empty());
    let folders = w.importer.folders_of_title(show).unwrap();
    assert_eq!((folders.path.as_str(), folders.complete), ("Shows/Final Name (2020)", false));
    w.importer.make_title_folders(show, None).unwrap();
    assert!(w.root.join("Working Name (2020)/Season 01").is_dir());

    // What is put in the new one is found and imported there.
    file(&w.root.join("Final Name (2020)/Season 01/whatever.mkv"));
    let scan = w.importer.manual_scan(show).await.unwrap();
    assert_eq!((scan.files.len(), scan.files[0].guess.as_slice()), (1, &[first][..]));
}
