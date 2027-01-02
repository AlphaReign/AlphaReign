//! Several files that change their names together: a rename, a put-back by hand, a title that goes to another library,
//! an album (docs/nightly-search.md, *Several files at once*). A stop of the server at any moment loses nothing: what the
//! database does not know yet is taken back, and what it knows is carried to its end.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ar_catalog::Catalog;
use ar_db::{Db, Settings, now};
use ar_import::manual::{ManualChoice, clear_replaced, day_name};
use ar_import::switch::{At, Turn, Turns};
use ar_import::{Importer, REPLACED_FOLDER};
use ar_jobs::Jobs;
use ar_lifecycle::Lifecycle;

/// The four kinds of work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    Rename,
    PutBack,
    NewLibrary,
    Album,
    /// An album of a torrent, whose files stay where they are.
    Seeded,
    /// A put-back where both files have one name in the library, one size and one date.
    SameName,
}

const ALL: [Work; 6] = [Work::Rename, Work::PutBack, Work::NewLibrary, Work::Album, Work::Seeded, Work::SameName];

struct World {
    db: Db,
    importer: Importer,
    data: PathBuf,
}

/// A silent sound file with these words in it.
fn sound(words: &str) -> Vec<u8> {
    let samples = format!("<<{words}>>{}", " ".repeat(4000 - words.len())).into_bytes();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + samples.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    for (number, bytes) in [(1, 2), (1, 2), (8000, 4), (8000, 4), (1, 2), (8, 2u32)] {
        wav.extend(&u32::to_le_bytes(number)[..bytes as usize]);
    }
    wav.extend(b"data");
    wav.extend((samples.len() as u32).to_le_bytes());
    wav.extend(samples);
    wav
}

/// What was written in a file, whatever else is in it.
fn words(path: &Path) -> String {
    let Ok(bytes) = std::fs::read(path) else { return "gone".into() };
    let text = String::from_utf8_lossy(&bytes);
    let words = text.split_once("<<").and_then(|(_, rest)| rest.split_once(">>")).map(|(words, _)| words.to_string());
    words.unwrap_or_else(|| format!("broken: {} bytes", bytes.len()))
}

fn with(db: Db, data: &Path) -> World {
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("music.check_complete", serde_json::json!(false)).unwrap();
    settings.set("jit.enabled", serde_json::json!(false)).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), data);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    let importer = Importer::new(db.clone(), jobs, catalog, lifecycle);
    World { db, importer, data: data.into() }
}

/// A film with the names of another app, an old file of it that is kept, a converted version, a series of two episodes,
/// and an album that is there and comes again.
fn world() -> World {
    let db = Db::open_temp().unwrap();
    let data = db.path().parent().unwrap().to_path_buf();
    let w = with(db, &data);
    w.fill();
    w
}

fn yesterday() -> String {
    day_name(now() - 86_400)
}

impl World {
    fn fill(&self) {
        let catalog = Catalog::new(self.db.clone(), Settings::load(self.db.clone()).unwrap(), &self.data);
        for (name, kind) in [("Films", "movie"), ("Other", "movie"), ("Shows", "series"), ("Music", "music")] {
            catalog.create_library(name, kind, "keep", 1).unwrap();
        }
        let kept = format!("{REPLACED_FOLDER}/{}/old folder/the first", yesterday());
        for (path, words) in [
            ("libraries/Films/old folder/a.film.mkv", "film"),
            ("libraries/Films/old folder/a.film.en.srt", "english"),
            ("libraries/Films/old folder/a.film.de.srt", "german"),
            ("libraries/Films/old folder/poster.jpg", "poster"),
            ("libraries/Films/old folder/more/notes.txt", "notes"),
            ("libraries/Films/.alphareign-versions/1-1/film.mp4", "version"),
            (&format!("libraries/Films/{kept}.mkv"), "first film"),
            (&format!("libraries/Films/{kept}.en.srt"), "first english"),
            ("libraries/Shows/a show/s1/one.mkv", "episode 1"),
            ("libraries/Shows/a show/s1/one.en.srt", "episode 1 english"),
            ("libraries/Shows/a show/s1/two.mkv", "episode 2"),
        ] {
            let path = self.data.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("<<{words}>>")).unwrap();
        }
        let music = "libraries/Music/The Made Up/Of Two (2001)";
        for (path, words) in [
            (format!("{music}/01 - One.wav"), "old one"),
            (format!("{music}/02 - Before.wav"), "old two"),
            (format!("{music}/cover.jpg"), "old cover"),
            ("downloads/usenet/1/01 - One.wav".into(), "new one"),
            ("downloads/usenet/1/02 - Two.wav".into(), "new two"),
            ("downloads/usenet/1/cover.jpg".into(), "new cover"),
        ] {
            let path = self.data.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, sound(words)).unwrap();
        }
        self.db
            .write()
            .execute_batch(&format!(
                "INSERT INTO user (id, username, role, created_at) VALUES (1, 'ana', 'admin', 1);
                 INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at) VALUES
                   (1, 'movie', 1, 'Made Up', 'made up', 2001, 1), (2, 'series', 3, 'A Show', 'a show', 2002, 1),
                   (3, 'artist', 4, 'The Made Up', 'made up', NULL, 1);
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at) VALUES
                   (1, 1, 'movie', NULL, NULL, NULL, NULL, 'on_disk', 1),
                   (2, 2, 'episode', 1, 1, 'First', NULL, 'on_disk', 1), (3, 2, 'episode', 1, 2, 'Second', NULL, 'on_disk', 1),
                   (4, 3, 'album', NULL, NULL, 'Of Two', '2001-03-12', 'on_disk', 1);
                 INSERT INTO media_file (id, item_id, library_id, path, size_bytes, quality, release_name, added_at, deleted_at, kept_path) VALUES
                   (1, 1, 1, 'old folder/the first.mkv', 14, 'WEB-720p', 'first film', 1, {at}, '{kept}.mkv'),
                   (2, 1, 1, 'old folder/a.film.mkv', 8, 'WEB-1080p', 'film', 2, NULL, NULL),
                   (3, 2, 3, 'a show/s1/one.mkv', 13, 'WEB-1080p', 'episode 1', 1, NULL, NULL),
                   (4, 3, 3, 'a show/s1/two.mkv', 13, 'WEB-1080p', 'episode 2', 1, NULL, NULL),
                   (5, 4, 4, 'The Made Up/Of Two (2001)/01 - One.wav', 4052, 'FLAC', 'old one', 1, NULL, NULL),
                   (6, 4, 4, 'The Made Up/Of Two (2001)/02 - Before.wav', 4052, 'FLAC', 'old two', 1, NULL, NULL);
                 INSERT INTO media_version (media_file_id, item_id, library_id, name, state, folder, created_at, updated_at)
                   VALUES (2, 1, 1, 'Small', 'ready', '.alphareign-versions/1-1', 1, 1);
                 INSERT INTO download (id, item_id, protocol, name, state, folder, created_at, is_upgrade)
                   VALUES (1, 4, 'usenet', 'The.Made.Up.Of.Two', 'importing', 'x', 1, 1);",
                at = now() - 86_400
            ))
            .unwrap();
    }

    /// What is otherwise before this work.
    fn made_for(self, work: Work) -> Self {
        if work == Work::SameName {
            let folder = self.data.join("libraries/Films/old folder");
            for (name, words) in [("a.film.mkv", "other film"), ("a.film.en.srt", "other english")] {
                std::fs::write(folder.join(name), format!("<<{words}>>")).unwrap();
            }
            self.db
                .write()
                .execute_batch(
                    "UPDATE media_file SET path = 'old folder/a.film.mkv' WHERE id = 1;
                     UPDATE media_file SET size_bytes = 14, release_name = 'other film' WHERE id = 2;",
                )
                .unwrap();
        }
        self
    }

    /// Do it, as the server would.
    async fn work(&self, work: Work, turns: Option<Turns>) -> Result<(), String> {
        let importer = turns.map_or(self.importer.clone(), |turns| self.importer.clone().with_turns(turns));
        match work {
            Work::Rename => {
                for title in [1, 2] {
                    let report = importer.rename_apply(title).map_err(|e| e.to_string())?;
                    if let Some(step) = report.skipped.first() {
                        return Err(step.problem.clone().unwrap_or_default());
                    }
                }
                Ok(())
            }
            // It was put back already.
            Work::PutBack | Work::SameName
                if self.importer.kept_files(None).unwrap().iter().all(|file| file.media_file_id != 1) =>
            {
                Ok(())
            }
            Work::PutBack | Work::SameName => importer.put_back_kept(1).map(drop).map_err(|e| e.to_string()),
            Work::NewLibrary if self.text("SELECT library_id FROM title WHERE id = 1") == ["2"] => Ok(()),
            Work::NewLibrary => importer.move_title(1, 2, 1).map(drop).map_err(|e| e.to_string()),
            Work::Album | Work::Seeded => {
                if work == Work::Seeded {
                    self.db.write().execute("UPDATE download SET protocol = 'torrent'", []).unwrap();
                }
                let folder = self.data.join("downloads/usenet/1");
                importer.import_download(1, &folder).await.map(drop).map_err(|e| e.to_string())
            }
        }
    }

    fn text(&self, sql: &str) -> Vec<String> {
        let conn = self.db.read().unwrap();
        let mut stmt = conn.prepare(sql).unwrap();
        let columns = stmt.column_count();
        let cell = |r: &ar_db::rusqlite::Row<'_>, at| match r.get_ref(at).unwrap() {
            ar_db::rusqlite::types::ValueRef::Integer(number) => number.to_string(),
            ar_db::rusqlite::types::ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
            _ => "-".to_string(),
        };
        let rows = stmt.query_map([], |r| Ok((0..columns).map(|at| cell(r, at)).collect::<Vec<_>>().join(" | ")));
        rows.unwrap().collect::<Result<_, _>>().unwrap()
    }

    /// Every file and folder, each file with its words, and hidden names too.
    fn disk(&self) -> Vec<(String, String)> {
        fn walk(top: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                // What hides our folders from others, and what a Mac leaves on its disks.
                if name.ends_with("ignore")
                    || name.starts_with("._")
                    || name == ".fseventsd"
                    || name == ".Spotlight-V100"
                {
                    continue;
                }
                let inside = path.strip_prefix(top).unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    walk(top, &path, out);
                    // Empty ones of our own folder stay until its day is over.
                    if !inside.contains(REPLACED_FOLDER) {
                        out.push((inside, "folder".into()));
                    }
                } else {
                    out.push((inside, words(&path)));
                }
            }
        }
        let mut out = Vec::new();
        for folder in ["libraries", "downloads"] {
            if self.data.join(folder).is_dir() {
                walk(&self.data, &self.data.join(folder), &mut out);
            }
        }
        out.retain(|(path, _)| path != "downloads" && path != "downloads/usenet" && path != "downloads/usenet/1");
        out.sort();
        out
    }

    fn records(&self) -> Vec<String> {
        let mut all = self.text(
            "SELECT 'file', id, item_id, library_id, path, size_bytes, deleted_at IS NOT NULL, kept_path FROM media_file ORDER BY id",
        );
        all.extend(self.text("SELECT 'title', id, library_id FROM title"));
        all.extend(self.text("SELECT 'item', id, state FROM item"));
        all.extend(self.text("SELECT 'version', library_id, folder FROM media_version"));
        all.extend(self.text("SELECT 'download', state FROM download"));
        all
    }

    fn open_lines(&self) -> Vec<String> {
        let mut all = Vec::new();
        for table in ["file_part", "file_switch", "file_old", "file_beside", "file_move", "file_move_step"] {
            all.extend(self.text(&format!("SELECT '{table}', * FROM {table}")));
        }
        all
    }

    /// What holds always: each file that is on record is there with its words, and nothing is half made.
    fn holds(&self, when: &str) {
        assert!(self.open_lines().is_empty(), "{when}: {:#?}", self.open_lines());
        let folder = |library: &str| ["", "Films", "Other", "Shows", "Music"][library.parse::<usize>().unwrap()];
        for row in self.text(
            "SELECT library_id, path, release_name FROM media_file WHERE deleted_at IS NULL
             UNION ALL SELECT library_id, kept_path, release_name FROM media_file WHERE kept_path IS NOT NULL",
        ) {
            let cells: Vec<&str> = row.split(" | ").collect();
            let file = self.data.join("libraries").join(folder(cells[0])).join(cells[1]);
            let is = words(&file);
            assert!(
                is == cells[2] || (cells[2] == "The.Made.Up.Of.Two" && is.starts_with("new ")),
                "{when}: {row}: {is}\n{:#?}",
                self.disk()
            );
        }
        let broken: Vec<_> = self
            .disk()
            .into_iter()
            .filter(|(path, words)| path.contains(".part") || words.contains("broken"))
            .collect();
        assert!(broken.is_empty(), "{when}: {broken:?}");
    }

    /// The words of all files, without what the work itself deletes.
    fn all_words(&self) -> BTreeSet<String> {
        self.disk()
            .into_iter()
            .map(|(_, words)| words)
            .filter(|words| !["folder", "old one", "old two"].contains(&words.as_str()))
            .collect()
    }
}

/// How the disks are: what happens always at some steps.
const DISKS: [(&str, &[At]); 3] =
    [("one disk", &[]), ("two disks", &[At::Across]), ("a disk without second names", &[At::Bringing, At::Linking])];

/// The `nth` time something happens this does, and it is counted how often anything happened.
fn at(nth: usize, turn: Turn, always: &[At]) -> (Turns, Arc<AtomicUsize>) {
    let (always, seen) = (always.to_vec(), Arc::new(AtomicUsize::new(0)));
    let count = seen.clone();
    let turns = Arc::new(move |step| {
        let now = count.fetch_add(1, Ordering::Relaxed) + 1;
        // Nothing goes on after a kill.
        if now == nth || (now > nth && nth > 0 && turn == Turn::Kill) {
            return turn;
        }
        if always.contains(&step) { Turn::Fail } else { Turn::Go }
    });
    (turns, seen)
}

/// Every work, on every disk, broken off at every single step: by a kill, and then once more while that is settled; or
/// by a disk that refuses it. Nothing is lost, and it is either as before or done; then it goes on to the same end.
async fn stopped_everywhere(work: Work) {
    for (disk, always) in DISKS {
        let whole = world().made_for(work);
        let (before, records) = (whole.disk(), whole.records());
        let every_word = whole.all_words();
        let (turns, seen) = at(0, Turn::Go, always);
        whole.work(work, Some(turns)).await.unwrap();
        whole.holds(&format!("{work:?} on {disk}"));
        let steps = seen.load(Ordering::Relaxed);
        assert!(steps > 4, "{work:?} on {disk}: {steps}");
        let (after, known) = (whole.disk(), whole.records());
        assert_ne!(before, after);
        assert!(whole.all_words().is_superset(&every_word), "{work:?} on {disk}");

        let mut w = world().made_for(work);
        for nth in 1..=steps {
            for turn in [Turn::Kill, Turn::Fail] {
                let when = format!("{work:?} on {disk}, {turn:?} at {nth} of {steps}");
                let (turns, _) = at(nth, turn, always);
                let said = w.work(work, Some(turns)).await;
                assert!(said.is_err() || turn == Turn::Fail, "{when}");
                if turn == Turn::Kill {
                    // Killed again and again while it is settled, each time a step later.
                    for again in 1..=6 {
                        let (turns, _) = at(again, Turn::Kill, &[]);
                        let _ = w.importer.clone().with_turns(turns).settle_switches().await;
                    }
                }
                w.importer.settle_switches().await.unwrap();
                w.holds(&when);
                assert!(w.all_words().is_superset(&every_word), "{when}: {:#?}", w.disk());
                let (disk_is, records_are) = (w.disk(), w.records());
                if (&disk_is, &records_are) == (&before, &records) {
                    continue;
                }
                // A rename is many small ones, each of which is done or not.
                if work != Work::Rename && turn == Turn::Kill {
                    assert_eq!(records_are, known, "{when}");
                }
                w.work(work, None).await.unwrap_or_else(|e| panic!("{when}: {e}"));
                w.holds(&when);
                if turn == Turn::Kill {
                    assert_eq!(w.disk(), after, "{when}");
                    assert_eq!(w.records(), known, "{when}");
                }
                w = world().made_for(work);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_is_stopped_at_any_step_is_as_before_or_done() {
    stopped_everywhere(Work::Rename).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_put_back_that_is_stopped_at_any_step_is_as_before_or_done() {
    stopped_everywhere(Work::PutBack).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_files_that_change_places_under_one_name_are_as_before_or_done_after_a_stop() {
    stopped_everywhere(Work::SameName).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_on_its_way_to_another_library_that_is_stopped_at_any_step_is_as_before_or_done() {
    stopped_everywhere(Work::NewLibrary).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_album_that_is_stopped_at_any_step_is_as_before_or_done() {
    stopped_everywhere(Work::Album).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_album_of_a_torrent_that_is_stopped_at_any_step_is_as_before_or_done() {
    stopped_everywhere(Work::Seeded).await;
}

/// A file that a person puts in by hand, killed at any step, has one name afterwards: also where it takes the place of
/// another, and where the two names of one file are what a kill left.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_put_in_by_hand_and_killed_at_any_step_has_one_name() {
    for name in ["by hand.mkv", "Made.Up.2001.1080p.WEB-DL.mkv"] {
        for (disk, always) in DISKS.into_iter().filter(|(disk, _)| *disk != "two disks") {
            for nth in 1.. {
                let when = format!("{name} on {disk}, killed at {nth}");
                let mut w = world();
                w.importer = w
                    .importer
                    .with_video_check(Arc::new(|_| Box::pin(async { ar_import::facts::VideoCheck::Readable })))
                    .with_facts_reader(Arc::new(|_| Box::pin(async { None })));
                let source = w.data.join("libraries/Films/old folder").join(name);
                let mut bytes = b"<<film by hand>>".to_vec();
                bytes.resize(2 << 20, 0);
                std::fs::write(&source, bytes).unwrap();
                let there = || w.disk().iter().filter(|(_, words)| words == "film by hand").count();
                // A file of this title has the name already that the new one gets.
                if name != "by hand.mkv" {
                    w.importer.rename_apply(1).unwrap();
                }
                let top = if name == "by hand.mkv" { "old folder" } else { "Made Up (2001)" };
                let choice = ManualChoice { path: format!("{top}/{name}"), item_ids: vec![1], replace: true };
                let (turns, seen) = at(nth, Turn::Kill, always);
                let importer = w.importer.clone().with_turns(turns);
                let _ = importer.manual_import(1, std::slice::from_ref(&choice), false, None).await.unwrap();
                w.importer.settle_switches().await.unwrap();
                assert_eq!(there(), 1, "{when}: {:#?}", w.disk());
                assert!(w.open_lines().is_empty(), "{when}: {:#?}", w.open_lines());
                if seen.load(Ordering::Relaxed) < nth {
                    assert!(nth > 5, "{when}");
                    break;
                }
            }
        }
    }
}

/// The kept files of a title that goes to another library go along: they can be put back there, and are deleted on the
/// day they would have been. The library it left can be removed.
#[tokio::test(flavor = "multi_thread")]
async fn kept_files_go_along_to_another_library() {
    let kept = format!("{REPLACED_FOLDER}/{}/old folder/the first", yesterday());
    for taken in [false, true] {
        let w = world();
        // Something in the other library has the same name among the kept files.
        let there = w.data.join("libraries/Other").join(format!("{kept}.mkv"));
        if taken {
            std::fs::create_dir_all(there.parent().unwrap()).unwrap();
            std::fs::write(&there, "<<of somebody>>").unwrap();
        }
        assert_eq!(w.importer.kept_files(Some(1)).unwrap().len(), 1);
        w.work(Work::NewLibrary, None).await.unwrap();
        w.holds("it moved");
        assert_eq!(words(&there), if taken { "of somebody" } else { "first film" });
        assert!(!w.data.join("libraries/Films").join(REPLACED_FOLDER).exists());
        let file = w.text("SELECT kept_path FROM media_file WHERE id = 1").remove(0);
        assert!(file.starts_with(&kept), "the folder of its day: {file}");

        // Back in its place, in the library where the title is now, and the other one is kept there.
        let listed = w.importer.kept_files(Some(1)).unwrap();
        assert_eq!(listed.iter().map(|file| file.media_file_id).collect::<Vec<_>>(), [1]);
        w.importer.put_back_kept(1).unwrap();
        w.holds("it is back");
        let folder = w.data.join("libraries/Other/old folder");
        assert_eq!(words(&folder.join("the first.mkv")), "first film");
        assert_eq!(words(&folder.join("the first.en.srt")), "first english");
        assert_eq!(w.importer.kept_files(Some(1)).unwrap()[0].media_file_id, 2);

        let catalog = Catalog::new(w.db.clone(), Settings::load(w.db.clone()).unwrap(), &w.data);
        catalog.delete_library(1).unwrap();
    }
    // It is deleted there when its 30 days are over, and not before.
    let w = world();
    w.work(Work::NewLibrary, None).await.unwrap();
    let root = w.data.join("libraries/Other");
    assert!(clear_replaced(&root, now() + 29 * 86_400).is_empty());
    assert_eq!(clear_replaced(&root, now() + 30 * 86_400).len(), 2);

    // Those of a takeover stay until that is done, also there.
    w.db.write()
        .execute_batch(
            "INSERT INTO takeover_list (id, state, created_at, finished_at, summary) VALUES (1, 'ready', 3, 4, '{}');
             INSERT INTO takeover_go (id, list_id, state, created_at) VALUES (1, 1, 'done', 5);
             INSERT INTO takeover_go_title (go_id, title_id, library_id, title, state, changed_at) VALUES (1, 1, 1, 'Made Up', 'done', 5);",
        )
        .unwrap();
    assert!(!ar_lifecycle::replaced::may_go(&w.db, 2, now()).unwrap());
    assert!(ar_lifecycle::replaced::may_go(&w.db, 3, now()).unwrap());
}

/// Two that are about the same files: the second is refused, whoever of them began first has its way.
#[tokio::test(flavor = "multi_thread")]
async fn files_that_are_being_moved_are_not_moved_by_another() {
    let w = world();
    let second = std::sync::Mutex::new(Vec::new());
    let other = w.importer.clone();
    let said = Arc::new(second);
    let (say, asked) = (said.clone(), AtomicUsize::new(0));
    let turns: Turns = Arc::new(move |step| {
        if step == At::Across && asked.fetch_add(1, Ordering::Relaxed) == 0 {
            let report = other.rename_apply(1).unwrap();
            let mut all: Vec<String> = report.skipped.into_iter().filter_map(|step| step.problem).collect();
            all.extend(report.done.into_iter().map(|step| format!("done: {}", step.to)));
            say.lock().unwrap().extend(all);
        }
        Turn::Go
    });
    w.work(Work::NewLibrary, Some(turns)).await.unwrap();
    let said = said.lock().unwrap();
    assert!(said[0].contains("being moved right now"), "{said:?}");
    assert!(said.iter().all(|one| !one.starts_with("done")), "{said:?}");
    w.holds("after both");
}

/// What lies under the name of a track and is not of this album is never written over: a file nobody knows is kept, and
/// that of another album stays where it is. The download of a torrent keeps its files as they are.
#[tokio::test(flavor = "multi_thread")]
async fn an_album_writes_over_nothing() {
    let album = "libraries/Music/The Made Up/Of Two (2001)";
    let w = world();
    std::fs::write(w.data.join(album).join("02 - Two.wav"), sound("of somebody")).unwrap();
    w.db.write().execute("UPDATE download SET protocol = 'torrent'", []).unwrap();
    let source = std::fs::read(w.data.join("downloads/usenet/1/01 - One.wav")).unwrap();
    w.work(Work::Album, None).await.unwrap();
    w.holds("a file nobody knows");
    assert_eq!(words(&w.data.join(album).join("02 - Two.wav")), "new two");
    let kept: Vec<_> =
        w.disk().into_iter().filter(|(path, _)| path.contains(REPLACED_FOLDER) && path.contains("Music")).collect();
    assert_eq!(kept.iter().map(|(_, words)| words.as_str()).collect::<Vec<_>>(), ["of somebody", "old cover"]);
    assert_eq!(std::fs::read(w.data.join("downloads/usenet/1/01 - One.wav")).unwrap(), source);

    // A track of another album.
    let w = world();
    w.db.write()
        .execute_batch(
            "INSERT INTO item (id, title_id, kind, name, air_date, state, state_changed_at) VALUES (9, 3, 'album', 'Of Two', '2001-01-01', 'on_disk', 1);
             UPDATE media_file SET item_id = 9 WHERE id = 5;",
        )
        .unwrap();
    let before = (w.disk(), w.records());
    assert!(w.work(Work::Album, None).await.unwrap_err().contains("not of this album"));
    assert_eq!((w.disk(), w.records()), before);
}

/// A subtitle whose new name is taken stays, and the video gets its name all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_subtitle_whose_name_is_taken_stays() {
    let w = world();
    std::fs::write(w.data.join("libraries/Films/old folder/Made Up (2001) WEB-1080p.en.srt"), "<<of somebody>>")
        .unwrap();
    w.work(Work::Rename, None).await.unwrap();
    w.holds("a subtitle in the way");
    let folder = w.data.join("libraries/Films/Made Up (2001)");
    for (name, is) in [
        ("a.film.en.srt", "english"),
        ("Made Up (2001) WEB-1080p.en.srt", "of somebody"),
        ("Made Up (2001) WEB-1080p.de.srt", "german"),
        ("Made Up (2001) WEB-1080p.mkv", "film"),
    ] {
        assert_eq!(words(&folder.join(name)), is, "{name}");
    }
}

/// What a Mac lays beside each file on some disks (`._film.mkv`) is no video, no subtitle and no track: not in a download,
/// not in a library that is looked through, and not in the folder of a title.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_mac_lays_beside_files_is_none_of_them() {
    let mut w = world();
    w.importer = w
        .importer
        .with_video_check(Arc::new(|_| Box::pin(async { ar_import::facts::VideoCheck::Readable })))
        .with_facts_reader(Arc::new(|_| Box::pin(async { None })));
    let big = |path: PathBuf, mib: u64| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path).unwrap().set_len(mib << 20).unwrap();
    };
    let download = w.data.join("downloads/usenet/2");
    big(download.join("film.mkv"), 60);
    big(download.join("._film.mkv"), 70);
    for name in ["film.en.srt", "._film.en.srt", "._English.srt"] {
        std::fs::write(download.join(name), "<<words>>").unwrap();
    }
    assert_eq!(ar_import::video_files(&download, 50 << 20), [download.join("film.mkv")]);
    assert_eq!(ar_import::find_video_file(&download, 50 << 20).unwrap(), download.join("film.mkv"));
    assert!(!ar_import::is_video_name("._film.mkv"));
    // Also where the download has one video, and every subtitle is taken for its.
    let subtitles = ar_catalog::downloaded_subtitles(&download.join("film.mkv"), true);
    assert_eq!(subtitles, [(download.join("film.en.srt"), ".en.srt".to_string())]);
    assert!(ar_catalog::subtitle_siblings(&download.join("._film.mkv")).is_empty());

    let films = w.data.join("libraries/Films");
    big(films.join("old folder/._new.mkv"), 60);
    assert!(w.importer.manual_scan(1).await.unwrap().files.iter().all(|file| !file.name.contains("._")));
    let scan = w.importer.scan_library(1).await.unwrap();
    assert!(scan.unmatched.iter().all(|(path, _)| !path.contains("._")), "{scan:?}");
    assert_eq!(scan.files, 0, "the others are too small");

    for name in ["._01 - One.wav", "._cover.jpg"] {
        std::fs::write(w.data.join("downloads/usenet/1").join(name), sound("of a Mac")).unwrap();
    }
    w.work(Work::Album, None).await.unwrap();
    let album = std::fs::read_dir(w.data.join("libraries/Music/The Made Up/Of Two (2001)")).unwrap();
    let mut names: Vec<String> = album.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["01 - One.wav", "02 - Two.wav", "cover.jpg"]);
    assert_eq!(w.text("SELECT count(*) FROM media_file WHERE item_id = 4 AND deleted_at IS NULL"), ["2"]);
}

/// The entry of the library is a link to the very file that comes in: nothing is done, and the file is not lost.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_the_file_that_comes_in_is_left_alone() {
    let mut w = world();
    w.importer = w
        .importer
        .with_video_check(Arc::new(|_| Box::pin(async { ar_import::facts::VideoCheck::Readable })))
        .with_facts_reader(Arc::new(|_| Box::pin(async { None })));
    w.importer.rename_apply(1).unwrap();
    let folder = w.data.join("libraries/Films/Made Up (2001)");
    let (link, file) = (folder.join("Made Up (2001) WEB-1080p.mkv"), folder.join("Made.Up.2001.1080p.WEB-DL.mkv"));
    std::fs::rename(&link, &file).unwrap();
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let before = (w.disk(), w.records());
    let path = "Made Up (2001)/Made.Up.2001.1080p.WEB-DL.mkv".to_string();
    let choice = ManualChoice { path, item_ids: vec![1], replace: true };
    let said = w.importer.manual_import(1, &[choice], false, None).await.unwrap();
    assert!(!said[0].imported, "{said:?}");
    w.importer.settle_switches().await.unwrap();
    assert_eq!((w.disk(), w.records()), before);
    assert_eq!((words(&file), words(&link)), ("film".to_string(), "film".to_string()));
}

// ----- real kills, on real disks --------------------------------------------------------------

/// A small disk of its own, as a file. It goes when the test is over.
#[cfg(target_os = "macos")]
struct Disk {
    at: PathBuf,
}

#[cfg(target_os = "macos")]
impl Disk {
    fn new(image: &Path, at: &Path, system: &str) -> Self {
        std::fs::create_dir_all(at).unwrap();
        let run = |command: &mut std::process::Command| {
            let out = command.output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        let hdiutil = || std::process::Command::new("hdiutil");
        run(hdiutil().args(["create", "-size", "64m", "-fs", system, "-volname", "ARGO"]).arg(image));
        run(hdiutil().args(["attach", "-nobrowse", "-mountpoint"]).arg(at).arg(image));
        Self { at: at.to_path_buf() }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Disk {
    fn drop(&mut self) {
        let _ = std::process::Command::new("hdiutil").args(["detach", "-force"]).arg(&self.at).output();
    }
}

/// Numbers that look like chance, and are the same each time.
#[cfg(target_os = "macos")]
struct Dice(u64);

#[cfg(target_os = "macos")]
impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most.max(1)
    }
}

/// The process that is killed: it does one work, or settles what another left, and takes a little time at each step.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the rounds start it"]
async fn one_that_is_killed() {
    let (Ok(data), Ok(db), Ok(work)) =
        (std::env::var("MOVES_DATA"), std::env::var("MOVES_DB"), std::env::var("MOVES_WORK"))
    else {
        return;
    };
    let w = with(Db::open(Path::new(&db)).unwrap(), Path::new(&data));
    let turns: Turns = Arc::new(|_| {
        std::thread::sleep(std::time::Duration::from_millis(3));
        Turn::Go
    });
    // From here on the time counts.
    std::fs::write(format!("{db}.ready"), "").unwrap();
    match ALL.into_iter().find(|one| format!("{one:?}") == work) {
        Some(work) => w.work(work, Some(turns)).await.unwrap(),
        None => w.importer.with_turns(turns).settle_switches().await.unwrap(),
    }
}

/// Every work is killed in its middle, by the system itself and at a moment of chance, at least twelve times on each
/// kind of disk; and what settles it is killed too. `cargo test -p ar-import --test moves -- --ignored --nocapture rounds`.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes small disks and kills processes: run by hand"]
async fn rounds_of_kills_on_real_disks() {
    let mut dice = Dice(0x5eed_1234_abcd);
    // What is hung in where. ExFAT and FAT32 know no second names.
    let layouts: [(&str, &[(&str, &str)]); 4] = [
        ("a normal disk", &[]),
        ("ExFAT", &[("libraries", "ExFAT")]),
        ("FAT32", &[("libraries", "MS-DOS FAT32")]),
        ("ExFAT and APFS", &[("libraries/Films", "ExFAT"), ("libraries/Other", "APFS"), ("libraries/Music", "ExFAT")]),
    ];
    for (layout, disks) in layouts {
        let home = Db::open_temp().unwrap();
        let data = home.path().parent().unwrap().to_path_buf();
        let _disks: Vec<Disk> = disks
            .iter()
            .enumerate()
            .map(|(n, (at, system))| Disk::new(&data.join(format!("{n}.dmg")), &data.join(at), system))
            .collect();
        let fresh = |name: &str| {
            for library in ["Films", "Other", "Shows", "Music"] {
                let folder = data.join("libraries").join(library);
                for path in std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    if name != ".fseventsd" && name != ".Spotlight-V100" && name != ".Trashes" {
                        let _ =
                            if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                    }
                }
            }
            let _ = std::fs::remove_dir_all(data.join("downloads"));
            let w = with(Db::open(&data.join(format!("{name}.db"))).unwrap(), &data);
            w.fill();
            w
        };
        for work in ALL {
            let w = fresh(&format!("{work:?}")).made_for(work);
            let (before, records, every_word) = (w.disk(), w.records(), w.all_words());
            let (turns, seen) = at(0, Turn::Go, &[]);
            w.work(work, Some(turns)).await.unwrap();
            w.holds(&format!("{work:?} on {layout}"));
            let (after, known) = (w.disk(), w.records());
            // About how long the other process needs.
            let long = seen.load(Ordering::Relaxed) as u64 * 5 + 30;
            let (mut middle, mut settling, mut back, mut forward) = (0, 0, 0, 0);
            for round in 0..400 {
                if middle >= 12 {
                    break;
                }
                let name = format!("{work:?}-{round}");
                let db = data.join(format!("{name}.db"));
                let w = fresh(&name).made_for(work);
                let killed = |what: &str, after: u64| {
                    let ready = PathBuf::from(format!("{}.ready", db.display()));
                    let _ = std::fs::remove_file(&ready);
                    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--ignored", "--exact", "one_that_is_killed"])
                        .envs([
                            ("MOVES_DATA", data.as_os_str()),
                            ("MOVES_DB", db.as_os_str()),
                            ("MOVES_WORK", what.as_ref()),
                        ])
                        .stdout(std::process::Stdio::null())
                        .spawn()
                        .unwrap();
                    while !ready.exists() && child.try_wait().unwrap().is_none() {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    std::thread::sleep(std::time::Duration::from_micros(after));
                    child.kill().unwrap();
                    !child.wait().unwrap().success()
                };
                let when = format!("{work:?} on {layout}, round {round}");
                let died = killed(&format!("{work:?}"), dice.below(long * 1000));
                if died && !w.open_lines().is_empty() {
                    middle += 1;
                    for _ in 0..2 {
                        if killed("settle", dice.below(25_000)) && !w.open_lines().is_empty() {
                            settling += 1;
                        }
                    }
                }
                w.importer.settle_switches().await.unwrap();
                w.holds(&when);
                assert!(w.all_words().is_superset(&every_word), "{when}: {:#?}", w.disk());
                if (w.disk(), w.records()) == (before.clone(), records.clone()) {
                    back += 1;
                } else {
                    forward += 1;
                    assert!(work == Work::Rename || w.records() == known, "{when}: {:#?}", w.records());
                }
                w.work(work, None).await.unwrap_or_else(|e| panic!("{when}: {e}"));
                w.holds(&when);
                assert_eq!(w.disk(), after, "{when}");
                assert_eq!(w.records(), known, "{when}");
            }
            println!(
                "{work:?} on {layout}: killed {middle} times in the middle and {settling} times while that was settled; {back} times as before, {forward} times done or a part of it"
            );
            assert!(middle >= 12, "{work:?} on {layout}");
        }
    }
}
