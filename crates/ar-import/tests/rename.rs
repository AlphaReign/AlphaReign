//! Renaming a title's folder and files to the current naming, after the naming changed.

use std::fs::File;
use std::path::{Path, PathBuf};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings};
use ar_import::Importer;
use ar_jobs::Jobs;
use ar_lifecycle::Lifecycle;

struct World {
    db: Db,
    importer: Importer,
    root: PathBuf,
    library: i64,
}

fn file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().set_len(1024).unwrap();
}

fn world(kind: &str) -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    let importer = Importer::new(db.clone(), jobs, catalog.clone(), lifecycle);
    let library = catalog.create_library("Shows", kind, "keep", 1).unwrap();
    let root = catalog.library_path(&library);
    World { db, importer, root, library: library.id }
}

/// A title of `kind` named `name` (`year`): its id.
fn title(w: &World, kind: &str, name: &str, year: i64) -> i64 {
    let conn = w.db.write();
    conn.execute(
        "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES (?1, ?2, ?3, ?3, ?4, 1)",
        params![kind, w.library, name, year],
    )
    .unwrap();
    conn.last_insert_rowid()
}

/// An item with a file on disk at `path`, recorded: the item's id.
fn on_disk(w: &World, title: i64, episode: Option<(i64, i64, &str)>, path: &str, quality: &str) -> i64 {
    let conn = w.db.write();
    match episode {
        Some((season, number, name)) => conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, name, state, state_changed_at)
             VALUES (?1, 'episode', ?2, ?3, ?4, 'on_disk', 1)",
            params![title, season, number, name],
        ),
        None => conn.execute(
            "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (?1, 'movie', 'on_disk', 1)",
            [title],
        ),
    }
    .unwrap();
    let item = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at) VALUES (?1, ?2, ?3, 1024, ?4, 1)",
        params![item, w.library, path, quality],
    )
    .unwrap();
    drop(conn);
    file(&w.root.join(path));
    item
}

fn paths(w: &World) -> Vec<String> {
    let conn = w.db.read().unwrap();
    let mut stmt = conn.prepare("SELECT path FROM media_file WHERE deleted_at IS NULL ORDER BY path").unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
}

const OLD: &str = "Beheneko- The Elf-Girl's Cat Is Secretly an S-Ranked Monster! (2025)";
const NEW: &str = "Beheneko - The Elf-Girl's Cat Is Secretly an S-Ranked Monster! (2025)";

#[tokio::test(flavor = "multi_thread")]
async fn a_series_in_the_old_form_keeps_its_folder_until_it_is_renamed_on_request() {
    let w = world("anime");
    let show = title(&w, "series", "Beheneko: The Elf-Girl's Cat Is Secretly an S-Ranked Monster!", 2025);
    let e1 = format!("{OLD}/Season 01/{OLD} - S01E01 - The Cat WEB-1080p.mkv");
    let e2 = format!("{OLD}/Season 01/{OLD} - S01E02 WEB-1080p.mkv");
    on_disk(&w, show, Some((1, 1, "The Cat")), &e1, "WEB-1080p");
    on_disk(&w, show, Some((1, 2, "Two: The Return")), &e2, "WEB-1080p");
    std::fs::write(w.root.join(format!("{OLD}/Season 01/{OLD} - S01E01 - The Cat WEB-1080p.en.srt")), "1\n").unwrap();
    std::fs::write(w.root.join(format!("{OLD}/poster.jpg")), "picture").unwrap();

    // New files go in the folder the series has, not in a second one.
    assert_eq!(
        w.importer
            .title_folder(show, "Beheneko: The Elf-Girl's Cat Is Secretly an S-Ranked Monster!", Some(2025))
            .unwrap(),
        OLD
    );

    // The plan: the folder as a whole, then each file whose name changes.
    let plan = w.importer.rename_plan(show).unwrap();
    assert_eq!(plan.steps[0].kind, "folder");
    assert_eq!((plan.steps[0].from.as_str(), plan.steps[0].to.as_str()), (OLD, NEW));
    let files: Vec<(&str, &str)> = plan.steps[1..].iter().map(|s| (s.from.as_str(), s.to.as_str())).collect();
    assert_eq!(
        files,
        [
            (
                format!("{NEW}/Season 01/{OLD} - S01E01 - The Cat WEB-1080p.mkv").as_str(),
                format!("{NEW}/Season 01/{NEW} - S01E01 - The Cat WEB-1080p.mkv").as_str()
            ),
            (
                format!("{NEW}/Season 01/{OLD} - S01E02 WEB-1080p.mkv").as_str(),
                format!("{NEW}/Season 01/{NEW} - S01E02 - Two - The Return WEB-1080p.mkv").as_str()
            ),
        ]
    );
    assert!(plan.steps.iter().all(|s| s.problem.is_none()));
    // A plan moves nothing.
    assert!(w.root.join(&e1).is_file());

    let report = w.importer.rename_apply(show).unwrap();
    assert_eq!((report.done.len(), report.skipped.len()), (3, 0), "{report:#?}");
    assert!(!w.root.join(OLD).exists(), "the old folder is gone");
    let new_e1 = format!("{NEW}/Season 01/{NEW} - S01E01 - The Cat WEB-1080p.mkv");
    assert!(w.root.join(&new_e1).is_file());
    assert!(w.root.join(new_e1.replace(".mkv", ".en.srt")).is_file(), "the subtitle went along");
    assert!(w.root.join(format!("{NEW}/poster.jpg")).is_file(), "what else was in the folder went along");
    assert_eq!(paths(&w), [new_e1.clone(), format!("{NEW}/Season 01/{NEW} - S01E02 - Two - The Return WEB-1080p.mkv")]);
    // Nothing is left to do, and new files go in the new folder now.
    assert!(w.importer.rename_plan(show).unwrap().steps.is_empty());
    assert_eq!(w.importer.title_folder(show, "Beheneko", Some(2025)).unwrap(), NEW);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_is_taken_is_skipped_and_said_and_the_rest_is_renamed() {
    let w = world("movie");
    let film = title(&w, "movie", "Mission: Impossible", 1996);
    let old = "Mission- Impossible (1996)/Mission- Impossible (1996) Bluray-1080p.mkv";
    on_disk(&w, film, None, old, "Bluray-1080p");
    // Someone made the new folder by hand, with a file of the new name in it.
    file(&w.root.join("Mission - Impossible (1996)/Mission - Impossible (1996) Bluray-1080p.mkv"));
    let plan = w.importer.rename_plan(film).unwrap();
    assert_eq!(plan.steps.len(), 1, "{plan:#?}");
    assert_eq!(plan.steps[0].problem.as_deref(), Some("A file with the new name is there already."));
    let report = w.importer.rename_apply(film).unwrap();
    assert_eq!((report.done.len(), report.skipped.len()), (0, 1));
    assert!(w.root.join(old).is_file(), "nothing is overwritten or lost");
    assert_eq!(paths(&w), [old]);

    // Another film, with no such clash, is renamed.
    let other = title(&w, "movie", "Ratio: 1:1", 2001);
    on_disk(&w, other, None, "Ratio- 1-1 (2001)/Ratio- 1-1 (2001) WEB-720p.mkv", "WEB-720p");
    let report = w.importer.rename_apply(other).unwrap();
    assert_eq!(report.done.len(), 2, "{report:#?}");
    assert!(w.root.join("Ratio - 1-1 (2001)/Ratio - 1-1 (2001) WEB-720p.mkv").is_file());

    // The library's list holds only the titles that would change.
    let plans = w.importer.rename_plans_of_library(w.library).unwrap();
    assert_eq!(plans.iter().map(|p| p.title_id).collect::<Vec<_>>(), [film]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_shared_with_another_title_is_not_moved_as_a_whole() {
    let w = world("series");
    let a = title(&w, "series", "Show: One", 2020);
    let b = title(&w, "series", "Show- One", 2020);
    on_disk(
        &w,
        a,
        Some((1, 1, "A")),
        "Show- One (2020)/Season 01/Show- One (2020) - S01E01 - A WEB-720p.mkv",
        "WEB-720p",
    );
    on_disk(
        &w,
        b,
        Some((1, 2, "B")),
        "Show- One (2020)/Season 01/Show- One (2020) - S01E02 - B WEB-720p.mkv",
        "WEB-720p",
    );
    let plan = w.importer.rename_plan(a).unwrap();
    assert!(plan.steps.iter().all(|s| s.kind == "file"), "{plan:#?}");
    w.importer.rename_apply(a).unwrap();
    assert!(w.root.join("Show- One (2020)/Season 01/Show- One (2020) - S01E02 - B WEB-720p.mkv").is_file());
    assert!(w.root.join("Show - One (2020)/Season 01/Show - One (2020) - S01E01 - A WEB-720p.mkv").is_file());
}
