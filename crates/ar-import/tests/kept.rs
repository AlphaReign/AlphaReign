//! Files that are kept when others take their place, and files that come into a library: what is there is never written
//! over, and a stop of the server at any moment loses nothing (docs/nightly-search.md, *A file that has the name of the
//! new one*).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_import::switch::{At, Turn, Turns};
use ar_import::{ImportError, Importer, REPLACED_FOLDER, Verdict};
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, Lifecycle};

/// As small as a film or an episode may be.
const BYTES: u64 = 60 * 1024 * 1024;

struct World {
    db: Db,
    importer: Importer,
    data_dir: PathBuf,
}

/// A video that is known by its first words.
fn video(path: &Path, words: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = File::create(path).unwrap();
    file.write_all(format!("{words}\n").as_bytes()).unwrap();
    file.set_len(BYTES).unwrap();
}

fn words(path: &Path) -> String {
    let mut start = [0; 64];
    let read = File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).read(&mut start).unwrap();
    String::from_utf8_lossy(&start[..read]).lines().next().unwrap().to_string()
}

/// A library of films with one that is on its way. What its files replace is kept.
fn world(keep_replaced: bool) -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    let importer = Importer::new(db.clone(), jobs, catalog.clone(), lifecycle.clone())
        .with_video_check(Arc::new(|_| Box::pin(async { ar_import::facts::VideoCheck::Readable })))
        .with_facts_reader(Arc::new(|_| Box::pin(async { None })))
        .with_judge(Arc::new(move |_| Box::pin(async move { Verdict::Take { keep_replaced } })));
    let library = catalog.create_library("Films", "movie", "keep", 1).unwrap().id;
    {
        let conn = db.write();
        conn.execute("INSERT INTO user (username, role, created_at) VALUES ('ana', 'user', 1)", []).unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('movie', ?1, 'Made Up', 'made up', 2001, 1)",
            [library],
        )
        .unwrap();
        conn.execute("INSERT INTO item (title_id, kind, state_changed_at) VALUES (1, 'movie', 1)", []).unwrap();
    }
    lifecycle.request_title(1, false, 1).unwrap();
    lifecycle.transition(1, ItemState::Downloading, None).unwrap();
    World { db, importer, data_dir }
}

impl World {
    fn run(&self, sql: &str) {
        self.db.write().execute_batch(sql).unwrap();
    }

    fn number(&self, sql: &str) -> i64 {
        self.db.read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn texts(&self, sql: &str) -> Vec<String> {
        let conn = self.db.read().unwrap();
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    fn library(&self) -> PathBuf {
        self.data_dir.join("libraries/Films")
    }

    /// Make the film a series with five episodes, of which the third is on its way.
    fn series(&self) {
        self.run(
            "UPDATE library SET kind = 'series'; UPDATE title SET kind = 'series', name = 'Made Up Show';
             UPDATE item SET kind = 'episode', season_number = 1, episode_number = 3;
             INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at)
             VALUES (1, 'episode', 1, 1, 'wanted', 1), (1, 'episode', 1, 2, 'not_on_disk', 1),
                    (1, 'episode', 1, 4, 'wanted', 1), (1, 'episode', 1, 5, 'wanted', 1)",
        );
    }

    /// The video files of the library by their path, each with its first words: those in use, and the kept ones.
    fn videos(&self) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() { walk(&path, out) } else { out.push(path) }
            }
        }
        let mut files = Vec::new();
        walk(&self.library(), &mut files);
        let videos = files.iter().filter(|f| f.extension().is_some_and(|e| e == "mkv" || e == "part"));
        let named = videos.map(|f| (f.strip_prefix(self.library()).unwrap().to_str().unwrap().to_string(), words(f)));
        named.partition(|(path, _)| !path.starts_with(REPLACED_FOLDER))
    }

    /// What the records say: each item with its file.
    fn known(&self) -> BTreeMap<String, String> {
        let rows = self.texts(
            "SELECT coalesce(i.episode_number, 0) || '|' || f.path FROM media_file f JOIN item i ON i.id = f.item_id WHERE f.deleted_at IS NULL",
        );
        let count = rows.len();
        let known: BTreeMap<String, String> = rows
            .iter()
            .map(|row| row.split_once('|').unwrap())
            .map(|(item, path)| (item.to_string(), words(&self.library().join(path))))
            .collect();
        assert_eq!(known.len(), count, "an item has two files: {rows:?}");
        known
    }

    fn open_lines(&self) -> i64 {
        self.number(
            "SELECT (SELECT count(*) FROM file_part) + (SELECT count(*) FROM file_switch) + (SELECT count(*) FROM file_old) + (SELECT count(*) FROM file_beside)",
        )
    }

    fn stays(&self, download: i64) {
        self.run(&format!("UPDATE download SET protocol = 'torrent' WHERE id = {download}"));
    }

    /// Everything is as if nobody had ever been killed.
    fn is_whole(&self, when: &str) {
        assert_eq!(self.open_lines(), 0, "{when}");
        let (there, kept) = self.videos();
        let live: BTreeSet<String> =
            self.texts("SELECT path FROM media_file WHERE deleted_at IS NULL").into_iter().collect();
        assert_eq!(there.into_keys().collect::<BTreeSet<_>>(), live, "{when}: files, and those on record");
        let records: BTreeSet<String> =
            self.texts("SELECT kept_path FROM media_file WHERE kept_path IS NOT NULL").into_iter().collect();
        assert_eq!(kept.into_keys().collect::<BTreeSet<_>>(), records, "{when}: kept files, and those on record");
    }

    /// A download that is there, with its folder.
    fn download(&self, release: &str) -> (i64, PathBuf) {
        let conn = self.db.write();
        conn.execute(
            "INSERT INTO download (item_id, protocol, name, state, folder, created_at, is_upgrade)
             VALUES (1, 'usenet', ?1, 'importing', 'x', ?2, (SELECT state = 'on_disk' FROM item WHERE id = 1))",
            params![release, now()],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        let folder = self.data_dir.join(format!("downloads/usenet/{id}"));
        std::fs::create_dir_all(&folder).unwrap();
        (id, folder)
    }
}

/// What happens at the steps. `at` happens the nth time it comes to that step, the others always.
fn turns(at: (At, usize, Turn), always: &[(At, Turn)]) -> Turns {
    let (always, seen) = (always.to_vec(), AtomicUsize::new(0));
    Arc::new(move |step| {
        if step == at.0 && seen.fetch_add(1, Ordering::Relaxed) + 1 == at.1 {
            return at.2;
        }
        always.iter().find(|(other, _)| *other == step).map_or(Turn::Go, |(_, turn)| *turn)
    })
}

/// A disk that knows second names, and one that does not.
const DISKS: [Turn; 2] = [Turn::Go, Turn::Fail];

/// The steps of a file that gets a name nothing has.
const STEPS: [At; 5] = [At::Bringing, At::Brought, At::Placing, At::Placed, At::Known];

#[tokio::test(flavor = "multi_thread")]
async fn a_new_film_survives_a_kill_at_every_step() {
    for (disk, stays, step, start) in DISKS
        .into_iter()
        .flat_map(|disk| [false, true].map(|stays| (disk, stays)))
        .flat_map(|(disk, stays)| STEPS.map(|step| (disk, stays, step)))
        .flat_map(|(disk, stays, step)| [true, false].map(|start| (disk, stays, step, start)))
    {
        // Without second names a file that is moved has no hidden one.
        if (disk, stays, step) == (Turn::Fail, false, At::Brought) {
            continue;
        }
        let when = format!("{disk:?} stays {stays} {step:?} start {start}");
        let w = world(true);
        let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
        if stays {
            w.stays(id);
        }
        let source = folder.join("film.mkv");
        video(&source, "the film");
        let broken = w.importer.clone().with_turns(turns((step, 1, Turn::Kill), &[(At::Bringing, disk)]));
        assert!(broken.import_download(id, &folder).await.is_err(), "{when}");
        if step == At::Known {
            assert_eq!(w.known()["0"], "the film", "{when}");
            assert_eq!(w.texts("SELECT state FROM download"), ["imported"], "{when}");
        } else {
            assert_eq!((w.known().len(), w.open_lines()), (0, 1), "{when}");
        }
        if start {
            w.importer.settle_switches().await.unwrap();
            assert_eq!(w.open_lines(), 0, "{when}");
            if step != At::Known {
                assert!(w.videos().0.is_empty(), "{when}: {:?}", w.videos());
                assert_eq!(words(&source), "the film", "{when}");
            }
        }
        let usual = w.importer.clone().with_turns(turns((step, 0, Turn::Go), &[(At::Bringing, disk)]));
        let imported = usual.import_download(id, &folder).await.unwrap_or_else(|e| panic!("{when}: {e}"));
        assert_eq!((imported.item_ids.as_slice(), w.known()["0"].as_str()), ([1].as_slice(), "the film"), "{when}");
        assert_eq!(
            w.texts("SELECT state FROM download UNION ALL SELECT state FROM item"),
            ["imported", "on_disk"],
            "{when}"
        );
        assert_eq!(w.number("SELECT count(*) FROM history WHERE kind = 'imported'"), 1, "{when}");
        assert_eq!(w.number("SELECT count(*) FROM media_file"), 1, "{when}");
        if stays {
            assert_eq!(words(&source), "the film", "{when}");
        }
        w.is_whole(&when);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_survives_a_kill_at_every_step_of_every_file() {
    for (disk, stays) in [(Turn::Go, false), (Turn::Go, true), (Turn::Fail, false), (Turn::Fail, true)] {
        for step in STEPS {
            for nth in 1..=4 {
                if (disk, stays, step) == (Turn::Fail, false, At::Brought) {
                    continue;
                }
                let when = format!("{disk:?} stays {stays} {step:?} {nth}");
                let w = world(true);
                w.series();
                let (id, folder) = w.download("Made.Up.Show.S01.1080p.WEB-DL.H.264-ONE");
                if stays {
                    w.stays(id);
                }
                // The last file holds two episodes.
                for name in ["S01E01", "S01E02", "S01E03", "S01E04E05"] {
                    video(&folder.join(format!("Made.Up.Show.{name}.1080p.mkv")), name);
                    std::fs::write(folder.join(format!("Made.Up.Show.{name}.1080p.en.srt")), name).unwrap();
                }
                let broken = w.importer.clone().with_turns(turns((step, nth, Turn::Kill), &[(At::Bringing, disk)]));
                assert!(broken.import_download(id, &folder).await.is_err(), "{when}");
                // What is known is there, and a file with two episodes is known for both.
                let known = w.known();
                assert_eq!(known.contains_key("4"), known.contains_key("5"), "{when}");
                w.importer.settle_switches().await.unwrap();
                let usual = w.importer.clone().with_turns(turns((step, 0, Turn::Go), &[(At::Bringing, disk)]));
                let imported = usual.import_download(id, &folder).await.unwrap_or_else(|e| panic!("{when}: {e}"));
                assert_eq!(imported.item_ids.iter().collect::<BTreeSet<_>>().len(), 5, "{when}");
                let all = [("1", "S01E01"), ("2", "S01E02"), ("3", "S01E03"), ("4", "S01E04E05"), ("5", "S01E04E05")];
                assert_eq!(w.known(), all.map(|(a, b)| (a.to_string(), b.to_string())).into(), "{when}");
                for path in w.texts("SELECT path FROM media_file") {
                    let video = w.library().join(path);
                    let beside = std::fs::read_to_string(video.with_extension("en.srt")).unwrap_or_default();
                    assert_eq!(beside, words(&video), "{when}: its own subtitles");
                }
                assert_eq!(w.number("SELECT count(*) FROM item WHERE state = 'on_disk'"), 5, "{when}");
                assert_eq!(w.number("SELECT count(*) FROM media_file"), 5, "{when}");
                assert_eq!(w.texts("SELECT state FROM download"), ["imported"], "{when}");
                w.is_whole(&when);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_better_film_with_another_name_survives_a_kill_at_every_step() {
    for (keeps, disk) in [(true, Turn::Go), (true, Turn::Fail), (false, Turn::Go), (false, Turn::Fail)] {
        for step in STEPS.into_iter().chain([At::Leaving, At::Left]) {
            if (disk, step) == (Turn::Fail, At::Brought) || (!keeps && matches!(step, At::Leaving | At::Left)) {
                continue;
            }
            let when = format!("keeps {keeps} {disk:?} {step:?}");
            let w = world(keeps);
            let (id, folder) = w.download("Made.Up.2001.720p.WEB-DL.H.264-OLD");
            video(&folder.join("film.mkv"), "old");
            std::fs::write(folder.join("film.en.srt"), "old words").unwrap();
            let old = w.importer.import_download(id, &folder).await.unwrap();
            let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-NEW");
            video(&folder.join("film.mkv"), "new");
            let broken = w.importer.clone().with_turns(turns((step, 1, Turn::Kill), &[(At::Bringing, disk)]));
            assert!(broken.import_download(id, &folder).await.is_err(), "{when}");
            let after = matches!(step, At::Known | At::Leaving | At::Left);
            assert_eq!(w.known()["0"], if after { "new" } else { "old" }, "{when}");
            w.importer.settle_switches().await.unwrap();
            w.importer.import_download(id, &folder).await.unwrap_or_else(|e| panic!("{when}: {e}"));
            assert_eq!(w.known()["0"], "new", "{when}");
            w.is_whole(&when);
            let kept = w.importer.kept_files(Some(1)).unwrap();
            assert_eq!(kept.len(), usize::from(keeps), "{when}");
            let words_at = w.library().join(&old.path).with_extension("en.srt");
            assert!(!words_at.exists(), "{when}");
            if let Some(kept) = kept.first() {
                w.importer.put_back_kept(kept.media_file_id).unwrap();
                assert_eq!(w.known()["0"], "old", "{when}");
                assert_eq!(std::fs::read_to_string(&words_at).unwrap(), "old words", "{when}");
                w.is_whole(&when);
            } else {
                assert!(!w.library().join(REPLACED_FOLDER).exists(), "{when}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_better_film_with_the_same_name_survives_a_kill_also_when_nothing_is_kept() {
    for (disk, link) in [(Turn::Go, Turn::Go), (Turn::Fail, Turn::Go), (Turn::Fail, Turn::Fail)] {
        for step in [At::Written, At::Linking, At::Kept, At::Placing, At::Placed, At::Known] {
            let when = format!("{disk:?} {link:?} {step:?}");
            let w = world(false);
            let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
            video(&folder.join("film.mkv"), "old");
            w.importer.import_download(id, &folder).await.unwrap();
            let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
            video(&folder.join("film.mkv"), "new");
            let always = [(At::Bringing, disk), (At::Linking, link)];
            let broken = w.importer.clone().with_turns(turns((step, 1, Turn::Kill), &always));
            assert!(broken.import_download(id, &folder).await.is_err(), "{when}");
            w.importer.settle_switches().await.unwrap();
            assert_eq!(w.known()["0"], if step == At::Known { "new" } else { "old" }, "{when}");
            let usual = w.importer.clone().with_turns(turns((step, 0, Turn::Go), &always));
            usual.import_download(id, &folder).await.unwrap_or_else(|e| panic!("{when}: {e}"));
            assert_eq!((w.known()["0"].as_str(), w.videos().0.len()), ("new", 1), "{when}");
            // After the last step the old one waits among the kept files for its day to go.
            if step != At::Known {
                w.is_whole(&when);
                assert!(!w.library().join(REPLACED_FOLDER).exists(), "{when}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_is_taken_among_the_kept_files_is_never_written_over() {
    for link in DISKS {
        let w = world(true);
        let mut round = 0;
        let mut next = |w: &World| {
            round += 1;
            let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
            video(&folder.join("film.mkv"), &format!("round {round}"));
            (id, folder)
        };
        let usual = w.importer.clone().with_turns(turns((At::Written, 0, Turn::Go), &[(At::Linking, link)]));
        for _ in 0..2 {
            let (id, folder) = next(&w);
            usual.import_download(id, &folder).await.unwrap();
        }
        // The kept file is away for the moment: its name is still its own.
        let first = w.texts("SELECT kept_path FROM media_file WHERE kept_path IS NOT NULL").remove(0);
        let away = w.data_dir.join("away.mkv");
        std::fs::rename(w.library().join(&first), &away).unwrap();
        let (id, folder) = next(&w);
        usual.import_download(id, &folder).await.unwrap();
        assert!(!w.library().join(&first).exists(), "{link:?}");
        std::fs::rename(&away, w.library().join(&first)).unwrap();
        w.is_whole(&format!("{link:?}"));
        // So is one of a line that is still open, and of other subtitles with that name.
        let day = Path::new(&first).parent().unwrap().to_path_buf();
        std::fs::write(w.library().join(&day).join("Made Up (2001) WEB-720p.en.srt"), "of somebody").unwrap();

        // Somebody puts a file there between the choice of the name and the step: nothing is done.
        let (id, folder) = next(&w);
        let (db, library) = (w.db.clone(), w.library());
        let foreign = Arc::new(std::sync::Mutex::new(PathBuf::new()));
        let put = foreign.clone();
        let meddles = w.importer.clone().with_turns(Arc::new(move |step| {
            if step == At::Written {
                let conn = db.read().unwrap();
                let kept: String = conn.query_row("SELECT kept FROM file_switch", [], |r| r.get(0)).unwrap();
                *put.lock().unwrap() = library.join(kept);
                video(&put.lock().unwrap(), "foreign");
            }
            if step == At::Linking { link } else { Turn::Go }
        }));
        assert!(meddles.import_download(id, &folder).await.is_err(), "{link:?}");
        let foreign = foreign.lock().unwrap().clone();
        assert_eq!((words(&foreign).as_str(), w.known()["0"].as_str()), ("foreign", "round 3"), "{link:?}");
        assert_eq!(w.open_lines(), 0, "{link:?}");
        usual.import_download(id, &folder).await.unwrap();
        assert_eq!((words(&foreign).as_str(), w.known()["0"].as_str()), ("foreign", "round 4"), "{link:?}");
        std::fs::remove_file(&foreign).unwrap();
        w.is_whole(&format!("{link:?}"));
        assert_eq!(w.videos().1.into_values().collect::<Vec<_>>().len(), 3, "{link:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_waits_when_its_file_is_in_a_library_that_is_away() {
    let w = world(true);
    let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
    video(&folder.join("film.mkv"), "the film");
    let broken = w.importer.clone().with_turns(turns((At::Placed, 1, Turn::Kill), &[(At::Bringing, Turn::Fail)]));
    assert!(broken.import_download(id, &folder).await.is_err());
    assert!(!folder.join("film.mkv").exists());
    let away = w.data_dir.join("away");
    std::fs::rename(w.library(), &away).unwrap();
    std::fs::create_dir(w.library()).unwrap();
    // Not as a download without a video, which would be deleted.
    assert!(matches!(w.importer.import_download(id, &folder).await, Err(ImportError::Io(_))));
    std::fs::remove_dir(w.library()).unwrap();
    std::fs::rename(&away, w.library()).unwrap();
    w.importer.import_download(id, &folder).await.unwrap();
    assert_eq!(w.known()["0"], "the film");
    w.is_whole("back");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_nobody_knew_is_kept_when_a_new_one_gets_its_name() {
    for keeps in [true, false] {
        let w = world(keeps);
        let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
        video(&folder.join("film.mkv"), "new");
        video(&w.library().join("Made Up (2001)/Made Up (2001) WEB-1080p.mkv"), "of somebody");
        w.importer.import_download(id, &folder).await.unwrap();
        assert_eq!(w.known()["0"], "new");
        assert_eq!(w.videos().1.into_values().collect::<Vec<_>>(), ["of somebody"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_imported_by_hand_is_where_it_was_after_a_kill() {
    for disk in DISKS {
        for step in STEPS {
            if (disk, step) == (Turn::Fail, At::Brought) {
                continue;
            }
            let when = format!("{disk:?} {step:?}");
            let w = world(true);
            w.series();
            let path = "Made Up Show (2001)/a file S01E01.mkv";
            video(&w.library().join(path), "by hand");
            let choice = [ar_import::manual::ManualChoice { path: path.into(), item_ids: vec![2], replace: false }];
            let broken = w.importer.clone().with_turns(turns((step, 1, Turn::Kill), &[(At::Bringing, disk)]));
            let said = broken.manual_import(1, &choice, false, None).await.unwrap();
            assert!(!said[0].imported, "{when}: {}", said[0].message);
            w.importer.settle_switches().await.unwrap();
            if step == At::Known {
                assert_eq!(w.known()["1"], "by hand", "{when}");
                continue;
            }
            assert_eq!(w.videos().0, [(path.to_string(), "by hand".to_string())].into(), "{when}");
            let said = w.importer.manual_import(1, &choice, false, None).await.unwrap();
            assert!(said[0].imported, "{when}: {}", said[0].message);
            assert_eq!(w.known(), [("1".to_string(), "by hand".to_string())].into(), "{when}");
            w.is_whole(&when);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_very_long_name_is_kept_as_often_as_any_other() {
    for disk in DISKS {
        for stays in [false, true] {
            let w = world(true);
            w.run(&format!("UPDATE title SET name = '{}'", "Long and Longer ".repeat(20)));
            let usual = w
                .importer
                .clone()
                .with_turns(turns((At::Written, 0, Turn::Go), &[(At::Linking, disk), (At::Bringing, disk)]));
            for round in 0..4 {
                let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
                if stays {
                    w.stays(id);
                }
                video(&folder.join("film.mkv"), &format!("round {round}"));
                std::fs::write(folder.join("film.en.srt"), "words").unwrap();
                usual.import_download(id, &folder).await.unwrap_or_else(|e| panic!("{disk:?} {stays} {round}: {e}"));
            }
            w.is_whole(&format!("{disk:?} {stays}"));
            let (there, kept) = w.videos();
            assert_eq!((there.len(), kept.len()), (1, 3), "{disk:?} {stays}");
            for path in there.keys().chain(kept.keys()) {
                assert!(w.library().join(path).with_extension("en.srt").is_file(), "{disk:?} {stays} {path}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn quick_rounds_keep_every_file_and_never_leave_none() {
    const ROUNDS: usize = 200;
    let w = world(true);
    let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
    video(&folder.join("film.mkv"), "round 0");
    let first = w.importer.import_download(id, &folder).await.unwrap();
    let there = w.library().join(&first.path);

    let (ends, none) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let looks = {
        let (ends, none, there) = (ends.clone(), none.clone(), there.clone());
        std::thread::spawn(move || {
            let mut looks = 0usize;
            while !ends.load(Ordering::Relaxed) {
                if !there.exists() {
                    none.fetch_add(1, Ordering::Relaxed);
                }
                looks += 1;
            }
            looks
        })
    };
    for round in 1..=ROUNDS {
        let (id, folder) = w.download("Made.Up.2001.1080p.WEB-DL.H.264-ONE");
        video(&folder.join("film.mkv"), &format!("round {round}"));
        std::fs::write(folder.join("film.en.srt"), format!("words {round}")).unwrap();
        w.importer.import_download(id, &folder).await.unwrap();
    }
    ends.store(true, Ordering::Relaxed);
    assert!(looks.join().unwrap() > ROUNDS);

    let kept = w.texts("SELECT kept_path FROM media_file WHERE kept_path IS NOT NULL ORDER BY id");
    let found: BTreeSet<String> =
        kept.iter().map(|path| w.library().join(path)).filter(|path| path.is_file()).map(|path| words(&path)).collect();
    assert_eq!((kept.len(), found.len()), (ROUNDS, ROUNDS), "records, and kept files each with its own content");
    for (round, path) in kept.iter().enumerate() {
        let path = w.library().join(path);
        assert_eq!(words(&path), format!("round {round}"));
        if round > 0 {
            assert_eq!(std::fs::read_to_string(path.with_extension("en.srt")).unwrap(), format!("words {round}"));
        }
    }
    assert_eq!(words(&there), format!("round {ROUNDS}"));
    assert_eq!(none.load(Ordering::Relaxed), 0, "looks that found no file in the library");
    assert_eq!(w.number("SELECT (SELECT count(*) FROM file_part) + (SELECT count(*) FROM file_switch)"), 0);
    assert!(w.library().join(REPLACED_FOLDER).is_dir());
}
