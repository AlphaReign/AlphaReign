//! Rules for files that are not wanted, with invented films, an invented indexer and the real ffmpeg.
#![cfg(unix)]

#[path = "../../ar-torrent/tests/seeder/mod.rs"]
mod seeder;

#[path = "night/mod.rs"]
mod night;

#[path = "night/limits.rs"]
mod night_limits;

#[path = "night/places.rs"]
mod night_places;

#[path = "night/codec.rs"]
mod night_codec;
#[path = "night/names.rs"]
mod night_names;
#[path = "night/torrents.rs"]
mod night_torrents;
#[path = "night/reported.rs"]
mod reported;

#[path = "night/left_alone.rs"]
mod left_alone;

#[path = "night/broken_off.rs"]
mod broken_off;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_import::{ImportError, Importer};
use ar_jobs::Jobs;
use ar_lifecycle::ItemState;
use ar_rules::{Case, Rule, RuleInput};
use ar_server::AppState;
use axum::Router;
use axum::extract::{Query, State};
use axum::routing::get;
use serde_json::{Value, json};

/// The releases the invented indexer has: name and guid.
type Shelf = Arc<Mutex<Vec<(String, String)>>>;

async fn indexer(State(shelf): State<Shelf>, Query(q): Query<std::collections::HashMap<String, String>>) -> String {
    if q.get("t").map(String::as_str) == Some("caps") {
        return "<caps><server title=\"fake\"/></caps>".into();
    }
    let items: String = shelf
        .lock()
        .unwrap()
        .iter()
        .map(|(title, guid)| {
            // A pack for a dub has to fit on the disk the tests run on.
            let pack = title.contains(".S01.") && !title.contains("Dual-Audio");
            let said = guid.strip_prefix("mb-").and_then(|rest| rest.split('-').next()?.parse::<i64>().ok());
            let size = said.map_or(if pack { 45_000_000_000 } else { 9_000_000_000 }, |mb| mb << 20);
            format!(
                "<item><title>{title}</title><guid>{guid}</guid><link>http://indexer.test/get/{guid}</link>\
                 <pubDate>Wed, 21 Jan 2026 10:00:00 +0000</pubDate>\
                 <newznab:attr name=\"size\" value=\"{size}\"/></item>"
            )
        })
        .collect();
    format!("<rss xmlns:newznab=\"x\"><channel>{items}</channel></rss>")
}

/// Written into a film that ffprobe is to call Dolby Vision 5.
const VISION_5: &str = "invented-vision-5";
const RULE: i64 = 1;
const FIRST: &str = "Made.Up.Film.2020.2160p.WEB-DL.H.265-ONE";

struct World {
    state: AppState,
    importer: Importer,
    shelf: Shelf,
    data: PathBuf,
}

fn executable(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl World {
    async fn new() -> World {
        let db = Db::open_temp().unwrap();
        let data = db.path().parent().unwrap().to_path_buf();
        let settings = Settings::load(db.clone()).unwrap();
        settings.set("streaming.enabled", json!(true)).unwrap();
        settings.set("streaming.hardware", json!("none")).unwrap();
        settings.set("storage.min_free_gb", json!(0)).unwrap();
        // No film made here is Dolby Vision 5: this ffprobe says it of those that carry the word.
        let tools = data.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        executable(&tools.join("ffmpeg"), "#!/bin/sh\nexec ffmpeg \"$@\"\n");
        executable(
            &tools.join("ffprobe"),
            &format!(
                "#!/bin/sh\nfor f do :; done\ncase \"$f\" in *.alphareign-versions*) exec ffprobe \"$@\";; esac\nif head -c 400000 \"$f\" 2>/dev/null | grep -q {VISION_5}; then\n\
                 ffprobe \"$@\" | sed 's/\"codec_type\": \"video\",/&\"side_data_list\":[{{\"side_data_type\":\"DOVI configuration record\",\"dv_profile\":5,\"dv_bl_signal_compatibility_id\":0}}],/'\n\
                 else exec ffprobe \"$@\"; fi\n"
            ),
        );
        settings.set("streaming.ffmpeg_path", json!(tools.join("ffmpeg").to_string_lossy())).unwrap();

        let shelf = Shelf::default();
        let app = Router::new().route("/api", get(indexer)).with_state(shelf.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let jobs = Jobs::new(db.clone(), 1);
        let mut state = AppState::new(db.clone(), settings, jobs.clone(), data.clone(), None, data.join("media"));
        // How full this machine is does not change what a night brings.
        state.file_rules = state.file_rules.clone().with_free_room(|| None);
        state.indexers.create("newznab", "Invented", &url, "key").unwrap();
        db.write()
            .execute(
                "UPDATE quality_profile SET cutoff = NULL, upgrades_allowed = 1,
                        qualities = '[\"Bluray-2160p\",\"WEB-2160p\",\"Bluray-1080p\",\"WEB-1080p\"]' WHERE id = 2",
                [],
            )
            .unwrap();
        state.catalog.create_library("Films", "movie", "keep", 2).unwrap();
        let (one, two) = (state.streaming.clone(), state.streaming.clone());
        let importer = Importer::new(db.clone(), jobs, state.catalog.clone(), state.lifecycle.clone())
            .with_tools(move || one.ffmpeg(), move || two.ffprobe())
            .with_judge(state.file_rules.judge());
        db.write()
            .execute_batch(
                "INSERT INTO user (id, username, role, created_at) VALUES (1, 'sam', 'admin', 1);
                 INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
                   VALUES (1, 'movie', 1, 'Made Up Film', 'made up film', 2020, 1);
                 INSERT INTO external_id (title_id, source, value) VALUES (1, 'imdb', 'tt0000001');
                 INSERT INTO item (id, title_id, kind, state_changed_at) VALUES (1, 1, 'movie', 1);",
            )
            .unwrap();
        state.lifecycle.request_title(1, false, 1).unwrap();
        World { state, importer, shelf, data }
    }

    fn db(&self) -> &Db {
        &self.state.db
    }

    fn number(&self, sql: &str) -> i64 {
        self.db().read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn has(&self, releases: &[&str]) {
        *self.shelf.lock().unwrap() =
            releases.iter().enumerate().map(|(n, r)| (r.to_string(), format!("guid-{n}-{r}"))).collect();
    }

    /// A download of the film that is whole and waits for its import, with this file.
    fn arrived(&self, download: i64, film: &Path) {
        let folder = format!("{download}-x");
        let dir = self.data.join("media/downloads/usenet").join(&folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(film, dir.join("film.mp4")).unwrap();
        self.db()
            .write()
            .execute("UPDATE download SET state = 'importing', folder = ?1 WHERE id = ?2", params![folder, download])
            .unwrap();
    }

    fn download(&self, name: &str, more: &str) -> i64 {
        let conn = self.db().write();
        conn.execute(
            &format!("INSERT INTO download (item_id, protocol, name, state, created_at{more}) VALUES (1, 'usenet', ?1, 'queued', ?2{})",
                if more.is_empty() { "" } else { ", 1, 1" }),
            params![name, now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// What the server does with a download that is whole, up to its end.
    async fn import(&self, download: i64) -> Result<String, String> {
        let folder = match self.state.torrents.folder_of(download).unwrap() {
            Some(folder) if folder.is_dir() => folder,
            _ => self.state.usenet.folder_of(download).unwrap().unwrap(),
        };
        for _ in 0..3 {
            match self.importer.import_download(download, &folder).await {
                Ok(imported) => {
                    self.state.file_rules.refused(download, &imported.refused).unwrap();
                    if !self.state.file_rules.is_held(download).unwrap() {
                        self.state.usenet.remove_folder(download);
                    }
                    self.state.file_rules.work().await.unwrap();
                    return Ok(imported.path);
                }
                Err(ImportError::NotProven(files)) => {
                    self.state.file_rules.prove(download, &files).await.unwrap();
                }
                Err(ImportError::Unwanted(items)) => {
                    let why = items[0].why.clone();
                    self.state.usenet.mark(download, "failed", Some(&why)).unwrap();
                    self.state.file_rules.refused(download, &items).unwrap();
                    if !self.state.file_rules.is_held(download).unwrap() {
                        self.state.usenet.remove_folder(download);
                    }
                    return Err(why);
                }
                Err(ImportError::NotWanted) => return Err("not wanted".into()),
                Err(ImportError::Watched) => return Err("somebody watches".into()),
                Err(other) => panic!("{other}"),
            }
        }
        panic!("it is proven again and again");
    }

    /// The film comes for the first time.
    async fn first(&self, film: &Path) -> i64 {
        self.state.lifecycle.transition(1, ItemState::Downloading, None).unwrap();
        let download = self.download(FIRST, "");
        self.arrived(download, film);
        self.import(download).await.unwrap();
        self.number("SELECT max(id) FROM media_file")
    }

    /// The rule goes on, and the release it takes: its download and name.
    async fn search(&self) -> Option<(i64, String)> {
        // Two failures within an hour hold an item back, and the next search is hours away.
        let sql = "UPDATE download SET finished_at = finished_at - 7200 WHERE state = 'failed'";
        self.db().write().execute(sql, []).unwrap();
        self.db()
            .write()
            .execute("UPDATE file_case SET next_at = 0, packs_at = NULL WHERE state = 'searching'", [])
            .unwrap();
        self.state.file_rules.work().await.unwrap();
        let case = self.case()?;
        let id = self.number("SELECT max(id) FROM download");
        (case.state == "downloading").then(|| (id, case.release.unwrap()))
    }

    fn case(&self) -> Option<Case> {
        self.state.file_rules.cases(None, 10).unwrap().into_iter().next()
    }

    async fn switch(&self, id: i64, on: bool, action: &str) -> Rule {
        let rule = self.state.file_rules.rule(id).unwrap();
        let input = RuleInput {
            name: rule.name,
            condition: rule.condition,
            value: rule.value,
            action: action.into(),
            profile_id: rule.profile_id,
            library_ids: vec![],
            enabled: on,
        };
        self.state.file_rules.save(Some(id), &input).await.unwrap()
    }

    /// A series of six episodes that have all aired. Its first ones are there, with these files.
    async fn series(&self, there: &[&Path]) {
        self.state.catalog.create_library("Series", "series", "keep", 2).unwrap();
        self.db()
            .write()
            .execute_batch(
                "INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
                   VALUES (2, 'series', 2, 'Made Up Show', 'made up show', 2020, 1);
                 INSERT INTO external_id (title_id, source, value) VALUES (2, 'tvdb', '2');
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, air_date, runtime_minutes, state_changed_at)
                   SELECT 10 + value, 2, 'episode', 1, value, '2020-01-0' || value, 45, 1 FROM json_each('[1,2,3,4,5,6]');",
            )
            .unwrap();
        for (n, file) in (1..).zip(there) {
            self.state.lifecycle.transition(10 + n, ItemState::Wanted, None).unwrap();
            self.state.lifecycle.transition(10 + n, ItemState::Downloading, None).unwrap();
            let name = format!("Made.Up.Show.S01E0{n}.1080p.WEB-DL.H.265-ONE");
            let download = self.download(&name, "");
            let own = "UPDATE download SET item_id = ?1 WHERE id = ?2";
            self.db().write().execute(own, params![10 + n, download]).unwrap();
            self.arrived(download, file);
            self.import(download).await.unwrap();
        }
    }

    /// A season pack that is whole and waits for its import, with these files by their episodes.
    fn pack_arrived(&self, download: i64, files: &[(&str, &Path)]) -> PathBuf {
        let folder = format!("{download}-pack");
        let dir = self.data.join("media/downloads/usenet").join(&folder);
        std::fs::create_dir_all(&dir).unwrap();
        for (episode, file) in files {
            std::fs::copy(file, dir.join(format!("Made.Up.Show.{episode}.2160p.BluRay.H.265-PACK.mp4"))).unwrap();
        }
        let sql = "UPDATE download SET state = 'importing', folder = ?1 WHERE id = ?2";
        self.db().write().execute(sql, params![folder, download]).unwrap();
        dir
    }

    /// The case of an episode: its state, tries and note.
    fn of(&self, episode: i64) -> (String, i64, String) {
        let cases = self.state.file_rules.cases(Some(2), 20).unwrap();
        let case = cases.into_iter().find(|c| c.item_id == 10 + episode).unwrap();
        (case.state, case.tries, case.note.unwrap_or_default())
    }

    /// The file an episode has now.
    fn file_of(&self, episode: i64) -> Vec<u8> {
        let path: String = self
            .db()
            .read()
            .unwrap()
            .query_row("SELECT path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL", [10 + episode], |r| {
                r.get(0)
            })
            .unwrap();
        let root = self.state.catalog.library_path(&self.state.catalog.library(2).unwrap());
        std::fs::read(root.join(path)).unwrap()
    }

    /// Where the films of the library are, and those that were replaced.
    fn films(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        self.files_in(1)
    }

    fn files_in(&self, library: i64) -> (Vec<PathBuf>, Vec<PathBuf>) {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    walk(&entry.path(), out);
                } else if entry
                    .path()
                    .extension()
                    .is_some_and(|e| ["mp4", "mkv"].iter().any(|known| e.eq_ignore_ascii_case(known)))
                {
                    out.push(entry.path());
                }
            }
        }
        let root = self.state.catalog.library_path(&self.state.catalog.library(library).unwrap());
        let mut all = Vec::new();
        walk(&root, &mut all);
        all.into_iter()
            .filter(|p| !p.to_string_lossy().contains(".alphareign-versions"))
            .partition(|p| !p.to_string_lossy().contains(ar_import::REPLACED_FOLDER))
    }
}

/// An invented film of six seconds, large enough to be taken for one: the rest of it is empty.
fn film(w: &World, name: &str, size: &str, word: &str) -> PathBuf {
    film_of(w, name, size, word, "6")
}

fn film_of(w: &World, name: &str, size: &str, word: &str, seconds: &str) -> PathBuf {
    use std::io::{Seek, SeekFrom, Write};
    let out = w.data.join(format!("{name}.mp4"));
    if !out.exists() {
        let run = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("testsrc2=size={size}:rate=10")])
            .args(["-f", "lavfi", "-i", "sine=frequency=300", "-t", seconds, "-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-movflags", "+faststart"])
            .args(["-metadata", &format!("comment={word}")])
            .arg(&out)
            .output()
            .unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let mut file = std::fs::OpenOptions::new().write(true).open(&out).unwrap();
        let end = file.seek(SeekFrom::End(0)).unwrap();
        file.write_all(&[&60_000_000u32.to_be_bytes()[..], b"free"].concat()).unwrap();
        file.set_len(end + 60_000_000).unwrap();
    }
    out
}

/// The same film with a sound track for each of these languages, the first one the default.
fn spoken(film: &Path, languages: &[&str]) -> PathBuf {
    use std::io::{Seek, SeekFrom, Write};
    let out = film.with_extension(format!("{}.mp4", languages.join("-")));
    let mut run = Command::new("ffmpeg");
    run.args(["-v", "error", "-y", "-i"]).arg(film).args(["-map", "0:v"]);
    for (n, language) in languages.iter().enumerate() {
        run.args(["-map", "0:a", &format!("-metadata:s:a:{n}"), &format!("language={language}")]);
        run.args([format!("-disposition:a:{n}").as_str(), if n == 0 { "default" } else { "0" }]);
    }
    let run = run.args(["-c", "copy", "-movflags", "+faststart"]).arg(&out).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let mut file = std::fs::OpenOptions::new().write(true).open(&out).unwrap();
    let end = file.seek(SeekFrom::End(0)).unwrap();
    file.write_all(&[&60_000_000u32.to_be_bytes()[..], b"free"].concat()).unwrap();
    file.set_len(end + 60_000_000).unwrap();
    out
}

/// The same film with a piece of its picture overwritten: it opens like any other.
fn broken(whole: &Path) -> PathBuf {
    use std::io::{Seek, SeekFrom, Write};
    let out = whole.with_extension("broken.mp4");
    std::fs::copy(whole, &out).unwrap();
    let mut file = std::fs::OpenOptions::new().write(true).open(&out).unwrap();
    let real = file.metadata().unwrap().len() - 60_000_000;
    file.seek(SeekFrom::Start(real / 2)).unwrap();
    file.write_all(&vec![0x5a; (real / 6) as usize]).unwrap();
    out
}

fn have_tools() -> bool {
    let there = Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success());
    if !there {
        eprintln!("ffmpeg is not installed; skipped");
    }
    there
}

#[tokio::test(flavor = "multi_thread")]
async fn after_the_update_every_rule_is_off_and_files_that_are_there_wait_for_the_button() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let rules = &w.state.file_rules;
    assert!(rules.rules().unwrap().iter().all(|r| !r.enabled && r.ready_made));
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-TWO"]);
    let file = w.first(&film(&w, "vision", "3840x2160", VISION_5)).await;
    w.state.streaming.read_facts(file, false).await.unwrap();
    rules.work().await.unwrap();
    assert!(w.case().is_none(), "no rule is on");
    let count = || rules.count().unwrap().into_iter().find(|f| f.rule_id == RULE).unwrap();
    assert_eq!((count().files, count().unread, count().list[0].title_name.as_str()), (1, 0, "Made Up Film"));
    assert!(rules.start_existing(RULE).is_err(), "it is off");

    w.switch(RULE, true, "replace").await;
    for _ in 0..3 {
        rules.work().await.unwrap();
    }
    assert!(w.case().is_none(), "nobody pressed the button");
    assert_eq!(w.number("SELECT count(*) FROM download"), 1);
    assert_eq!(w.number("SELECT count(*) FROM blocklist"), 0);

    assert_eq!(rules.start_existing(RULE).unwrap(), 1);
    assert_eq!((count().files, w.case().unwrap().state.as_str()), (0, "searching"));
    let blocked = w.state.indexers.blocklist(10).unwrap();
    assert_eq!(
        (blocked.len(), blocked[0].release_title.as_str(), blocked[0].reason_kind.as_str()),
        (1, FIRST, "Dolby Vision 5")
    );
    assert_eq!(w.search().await.unwrap().1, "Made.Up.Film.2020.2160p.WEB-DL.H.265-TWO");

    // Switched off, it lets go of everything, and the file is as before.
    w.switch(RULE, false, "replace").await;
    assert!(w.case().is_none());
    assert!(w.state.indexers.blocklist(10).unwrap().is_empty());
    assert_eq!(w.number("SELECT count(*) FROM job WHERE kind = 'cancel_download'"), 1);
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &film(&w, "plain", "3840x2160", "x"));
    assert_eq!(w.import(download).await.unwrap_err(), "not wanted");
    assert_eq!((w.films().0.len(), w.films().1.len()), (1, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_file_stays_until_another_one_is_as_good_and_was_read_to_its_end() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let vision = film(&w, "vision", "3840x2160", VISION_5);
    w.first(&vision).await;
    let case = w.case().unwrap();
    assert_eq!((case.state.as_str(), case.rule_name.as_str()), ("searching", "Dolby Vision 5"));
    let old = std::fs::read(&vision).unwrap();
    let same = |path: &Path| std::fs::read(path).unwrap() == old;

    // The same release at another indexer, one whose name says it, a smaller picture, a pack of films.
    w.has(&[
        "Made Up Film 2020 2160p WEB-DL H 265-ONE",
        "Made.Up.Film.2020.2160p.WEB-DL.DV.H.265-VISION",
        "Made.Up.Film.2020.1080p.BluRay.x264-SMALL",
    ]);
    assert!(w.search().await.is_none());

    // One that is broken in the middle, one that is Dolby Vision 5 after all: refused, one after the other.
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-BROKEN"]);
    let (download, _) = w.search().await.unwrap();
    let plain = film(&w, "plain", "3840x2160", "x");
    w.arrived(download, &broken(&plain));
    let why = w.import(download).await.unwrap_err();
    assert!(why.starts_with("The new file is not right: reading it to its end gave an error"), "{why}");
    assert!(same(&w.films().0[0]));
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-BROKEN", "Made.Up.Film.2020.2160p.WEB-DL.H.265-HIDDEN"]);
    let (download, name) = w.search().await.unwrap();
    assert!(name.ends_with("HIDDEN"), "the refused one is not taken again");
    w.arrived(download, &vision);
    let why = w.import(download).await.unwrap_err();
    assert!(why.starts_with("Dolby Vision 5: "), "{why}");
    let case = w.case().unwrap();
    assert_eq!((case.state.as_str(), case.tries), ("searching", 2));
    assert_eq!(w.state.indexers.blocklist(10).unwrap().len(), 3);
    assert!(same(&w.films().0[0]) && w.films().1.is_empty());

    // The right one has the same name in the library. The one from before is kept.
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-GOOD"]);
    let (download, _) = w.search().await.unwrap();
    w.arrived(download, &plain);
    w.import(download).await.unwrap();
    let (films, kept) = w.films();
    assert_eq!((films.len(), kept.len()), (1, 1));
    assert!(std::fs::read(&films[0]).unwrap() == std::fs::read(&plain).unwrap() && same(&kept[0]));
    let case = w.case().unwrap();
    assert_eq!(case.state, "solved");
    assert!(case.note.unwrap().contains("kept for 30 days"));
    assert!(w.search().await.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_of_a_new_file_goes_on_where_it_was_when_the_server_stopped() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    w.first(&film(&w, "vision", "3840x2160", VISION_5)).await;
    let bad = broken(&film(&w, "plain", "3840x2160", "x"));
    // What is noted is about this very file, or it is read from its beginning.
    for (name, other_size) in [("SEVEN", 1), ("EIGHT", 0)] {
        w.has(&[&format!("Made.Up.Film.2020.2160p.WEB-DL.H.265-{name}")]);
        let (download, _) = w.search().await.unwrap();
        w.arrived(download, &bad);
        let path = w.state.usenet.folder_of(download).unwrap().unwrap().join("film.mp4");
        let (size, modified) = ar_stream::facts::file_stamp(&path).unwrap();
        let read = json!({"size": size + other_size, "modified": modified, "to": 6.5});
        let note = json!({"path": path, "read": read}).to_string();
        w.db().write().execute("UPDATE file_case SET proving = ?1", [note]).unwrap();
        let done = w.import(download).await;
        // The broken place is in the part that was read before the stop, so only the first one finds it.
        assert_eq!(done.is_err(), other_size == 1, "{done:?}");
        let left: Option<String> =
            w.db().read().unwrap().query_row("SELECT proving FROM file_case", [], |r| r.get(0)).unwrap();
        assert_eq!(left, None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn another_release_keeps_the_languages_and_what_is_heard_first() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    w.db().write().execute("UPDATE title SET original_language = 'ja' WHERE id = 1", []).unwrap();
    let plain = film(&w, "plain", "1920x1080", "x");
    w.first(&spoken(&film(&w, "vision", "1920x1080", VISION_5), &["jpn", "eng", "fre"])).await;

    // One without the language that is heard first, one without another that is wanted.
    for (group, languages, lacks) in [("A", &["ger", "eng"][..], "Japanese"), ("B", &["jpn", "ger"], "English")] {
        w.has(&[&format!("Made.Up.Film.2020.2160p.WEB-DL.H.265-{group}")]);
        let (download, _) = w.search().await.unwrap();
        w.arrived(download, &spoken(&plain, languages));
        let why = w.import(download).await.unwrap_err();
        assert_eq!(why, format!("It has no sound in {lacks}, which the file there has."));
    }

    // Both are in it, and German goes first in the file: French is nobody's, so it may be missing.
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-C"]);
    let (download, _) = w.search().await.unwrap();
    w.arrived(download, &spoken(&plain, &["ger", "eng", "jpn"]));
    w.import(download).await.unwrap();
    assert_eq!(w.case().unwrap().state, "solved");

    // A browser would play the first track of the file as it is, so it does not get that.
    let start = async |containers: Value, audio: Value| {
        let request = json!({"itemId": 1, "audioTrack": audio, "profile": {"containers": containers,
            "video": [{"codec": "h264"}], "audio": [{"codec": "aac"}], "subtitles": {"text": ["webvtt"]}}});
        let started = w.state.streaming.start(1, serde_json::from_value(request).unwrap(), 0).await.unwrap();
        let started = serde_json::to_value(started).unwrap();
        (started["method"].as_str().unwrap().to_string(), started["audio"]["index"].as_u64().unwrap())
    };
    assert_eq!(start(json!(["mp4"]), json!(null)).await, ("remux".into(), 3));
    assert_eq!(start(json!(["mp4", "mkv"]), json!(null)).await, ("direct".into(), 3));
    assert_eq!(start(json!(["mp4"]), json!(1)).await, ("direct".into(), 1), "a person may choose German");

    // The file a person took by hand begins as it says itself.
    let by_hand = "INSERT INTO download (item_id, protocol, name, state, created_at, by_hand)
                   SELECT item_id, 'usenet', release_name, 'imported', 1, 1 FROM media_file WHERE deleted_at IS NULL";
    w.db().write().execute(by_hand, []).unwrap();
    assert_eq!(start(json!(["mp4"]), json!(null)).await, ("direct".into(), 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn three_that_are_not_right_are_enough_and_a_version_is_made_after_seven_days() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let vision = film(&w, "vision", "3840x2160", VISION_5);
    w.first(&vision).await;
    for (n, file) in [("A", film(&w, "small", "1280x720", "x")), ("B", vision.clone()), ("C", vision.clone())] {
        let name = format!("Made.Up.Film.2020.2160p.WEB-DL.H.265-{n}");
        w.has(&[&name]);
        let (download, _) = w.search().await.unwrap();
        w.arrived(download, &file);
        w.import(download).await.unwrap_err();
    }
    assert_eq!(w.case().unwrap().state, "given_up");
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-D"]);
    assert!(w.search().await.is_none());
    assert_eq!(w.number("SELECT count(*) FROM media_version"), 0);

    w.db().write().execute("UPDATE file_case SET since = since - 7 * 86400 - 1", []).unwrap();
    w.state.file_rules.work().await.unwrap();
    // No library and no title has a profile, and it is made all the same: 1080 lines, and not a copy.
    w.state.streaming.look_at_versions().unwrap();
    while w.state.streaming.make_next_version().await.unwrap() {}
    let case = w.case().unwrap();
    assert_eq!((case.version_state.as_deref(), case.version_reason), (Some("ready"), None));
    let made: (bool, String) = w
        .db()
        .read()
        .unwrap()
        .query_row("SELECT copied, facts FROM media_version", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    let facts: Value = serde_json::from_str(&made.1).unwrap();
    assert_eq!(
        (made.0, facts["streams"][0]["height"].as_i64(), facts["streams"][0]["hdr"].is_null()),
        (false, Some(1080), true)
    );

    // Asked for by a person, the search goes on.
    w.state.file_rules.search_again(w.number("SELECT max(id) FROM media_file")).unwrap();
    assert!(w.search().await.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_person_decides_goes_before_every_rule() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let rules = &w.state.file_rules;
    w.switch(RULE, true, "replace").await;
    let vision = film(&w, "vision", "3840x2160", VISION_5);
    let file = w.first(&vision).await;
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-TWO"]);
    let (download, _) = w.search().await.unwrap();

    // Kept: the download on its way is stopped, the release is allowed, and nothing replaces the file.
    rules.keep(file).unwrap();
    assert!(w.state.indexers.blocklist(10).unwrap().is_empty());
    assert_eq!(w.number("SELECT count(*) FROM job WHERE kind = 'cancel_download'"), 1);
    w.arrived(download, &film(&w, "plain", "3840x2160", "x"));
    assert_eq!(w.import(download).await.unwrap_err(), "not wanted");
    w.db().write().execute("UPDATE download SET state = 'cancelled' WHERE id = ?1", [download]).unwrap();
    assert!(w.search().await.is_none());
    assert_eq!(rules.count().unwrap()[0].left_alone, 1);

    // Not kept any more, the rule holds as for a new file; a release can be taken off the blocklist.
    rules.do_not_keep(file).unwrap();
    rules.work().await.unwrap();
    assert_eq!(w.case().unwrap().rule_id, Some(RULE));
    let entry = w.state.indexers.blocklist(10).unwrap()[0].id;
    w.state.indexers.unblock(entry).unwrap();
    assert!(w.state.indexers.blocklist(10).unwrap().is_empty());
    w.db().write().execute("DELETE FROM file_case", []).unwrap();
    w.db().write().execute("UPDATE download SET state = 'cancelled' WHERE state = 'queued'", []).unwrap();

    // A release chosen by hand is not looked at, whatever it is.
    let by_hand = w.download("Made.Up.Film.2020.2160p.WEB-DL.H.265-HAND", ", is_upgrade, by_hand");
    w.arrived(by_hand, &vision);
    w.import(by_hand).await.unwrap();
    assert!(w.case().is_none());
    assert_eq!(rules.start_existing(RULE).unwrap(), 0);

    // A better quality found by the search for upgrades is not put there when a rule does not want it.
    let upgrade = w.download("Made.Up.Film.2020.2160p.BluRay.H.265-UP", ", is_upgrade, for_rule");
    w.db().write().execute("UPDATE download SET for_rule = 0 WHERE id = ?1", [upgrade]).unwrap();
    w.arrived(upgrade, &vision);
    assert!(w.import(upgrade).await.unwrap_err().starts_with("Dolby Vision 5: "));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_a_rule_does_not_want_does_not_replace_a_good_file() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let plain = film(&w, "plain", "3840x2160", "x");
    w.first(&plain).await;
    assert!(w.case().is_none());
    let upgrade = w.download("Made.Up.Film.2020.2160p.BluRay.H.265-UP", ", is_upgrade, for_rule");
    w.db().write().execute("UPDATE download SET for_rule = 0 WHERE id = ?1", [upgrade]).unwrap();
    w.arrived(upgrade, &film(&w, "vision", "3840x2160", VISION_5));
    assert!(w.import(upgrade).await.unwrap_err().starts_with("Dolby Vision 5: "));
    assert!(std::fs::read(&w.films().0[0]).unwrap() == std::fs::read(&plain).unwrap());
    assert_eq!(w.state.indexers.blocklist(10).unwrap().len(), 1);

    // A title can be taken out of the rules.
    w.state.file_rules.set_title_rules(1, false).unwrap();
    let again = w.download("Made.Up.Film.2020.2160p.BluRay.H.265-UP2", ", is_upgrade, for_rule");
    w.db().write().execute("UPDATE download SET for_rule = 0 WHERE id = ?1", [again]).unwrap();
    w.arrived(again, &film(&w, "vision", "3840x2160", VISION_5));
    w.import(again).await.unwrap();
    assert!(w.case().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn own_rules_mark_or_convert_and_only_admins_see_them() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
    let router = ar_server::router(w.state.clone());
    tokio::spawn(async move {
        axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap();
    });
    for (name, role) in [("ana", "admin"), ("ben", "user")] {
        ar_server::auth::create_user(w.db(), name, "a made-up password", role).unwrap();
    }
    let http = reqwest::Client::new();
    let mut cookies = Vec::new();
    for name in ["ana", "ben"] {
        let body = json!({"username": name, "password": "a made-up password"});
        let answer = http.post(format!("{base}/auth/login")).json(&body).send().await.unwrap();
        let cookie = answer.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        cookies.push(cookie);
    }
    let call = async |who: usize, method: &str, path: &str, body: Value| {
        let request = http.request(method.parse().unwrap(), format!("{base}{path}")).header("cookie", &cookies[who]);
        let answer = request.json(&body).send().await.unwrap();
        (answer.status().as_u16(), answer.json::<Value>().await.unwrap_or_default())
    };
    for path in ["/file-rules", "/file-rules/found", "/file-rules/cases", "/titles/1/file-rules"] {
        assert_eq!(call(1, "GET", path, json!({})).await.0, 403, "{path}");
        assert_eq!(call(0, "GET", path, json!({})).await.0, 200, "{path}");
    }
    let rule = |action: &str, value: &str| json!({"name": "Small pictures", "condition": "smaller_than", "value": value, "action": action, "enabled": true});
    assert_eq!(call(0, "POST", "/file-rules", rule("convert", "1080")).await.0, 400, "a larger picture cannot be made");
    assert_eq!(call(0, "POST", "/file-rules", rule("mark", "700")).await.0, 400);
    let (status, made) = call(0, "POST", "/file-rules", rule("mark", "1080")).await;
    assert_eq!(status, 200, "{made}");
    let id = made["rule"]["id"].as_i64().unwrap();
    assert_eq!(call(0, "POST", "/file-rules", rule("mark", "1080")).await.0, 400, "the name is taken");
    assert_eq!(call(0, "DELETE", "/file-rules/1", json!({})).await.0, 400, "it came with AlphaReign");

    w.first(&film(&w, "small", "1280x720", "x")).await;
    let cases = call(0, "GET", "/titles/1/file-rules", json!({})).await.1;
    assert_eq!((&cases["on"], &cases["cases"][0]["state"]), (&json!(true), &json!("marked")), "{cases}");
    assert_eq!(w.number("SELECT count(*) FROM blocklist"), 0);

    // Another action: the file is counted anew, and converted after the button only.
    let convert =
        json!({"name": "x264", "condition": "container", "value": "ts", "action": "convert", "enabled": true});
    assert_eq!(call(0, "PUT", &format!("/file-rules/{id}"), convert).await.0, 200);
    assert_eq!(call(0, "GET", "/file-rules/cases", json!({})).await.1["cases"], json!([]));
    let larger = json!({"name": "HD", "condition": "smaller_than", "value": "1080", "action": "mark", "enabled": true});
    assert_eq!(call(0, "PUT", &format!("/file-rules/{id}"), larger).await.0, 200);
    let (_, found) = call(0, "GET", "/file-rules/found", json!({})).await;
    assert_eq!(found["found"].as_array().unwrap().iter().find(|f| f["ruleId"] == id).unwrap()["files"], 1);
    assert_eq!(call(0, "POST", &format!("/file-rules/{id}/existing"), json!({})).await.1["started"], 1);
    let file = w.number("SELECT max(id) FROM media_file");
    let take = format!("/media-files/{file}/take-shorter");
    assert_eq!((call(1, "POST", &take, json!({})).await.0, call(0, "POST", &take, json!({})).await.0), (403, 404));
    assert_eq!(call(0, "POST", &format!("/media-files/{file}/keep"), json!({})).await.0, 200);
    assert_eq!(call(0, "GET", "/file-rules/cases", json!({})).await.1["cases"][0]["state"], "kept");
    assert_eq!(call(0, "DELETE", &format!("/file-rules/{id}"), json!({})).await.0, 200);
}

const PACK: &str = "Made.Up.Show.S01.2160p.BluRay.H.265-PACK";

#[tokio::test(flavor = "multi_thread")]
async fn a_season_pack_replaces_the_one_episode_a_rule_met_and_no_other() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let (vision, plain) = (film(&w, "vision", "1920x1080", VISION_5), film(&w, "plain", "1920x1080", "x"));
    let new = film(&w, "new", "3840x2160", "x");
    w.series(&[&plain, &vision, &plain, &plain]).await;
    let bytes = |path: &Path| std::fs::read(path).unwrap();
    assert_eq!(w.of(2).0, "searching");

    // A release of the episode alone goes first, though the pack has the better quality.
    w.has(&[PACK, "Made.Up.Show.S01E02.1080p.WEB-DL.H.265-TWO"]);
    w.search().await;
    let name = "SELECT count(*) FROM download WHERE for_rule = 1 AND name LIKE '%S01E02%TWO'";
    assert_eq!((w.of(2).0.as_str(), w.number(name)), ("downloading", 1));
    let single = w.number("SELECT max(id) FROM download");
    w.arrived(single, &vision);
    w.import(single).await.unwrap_err();
    w.search().await;
    assert_eq!((w.of(2).0.as_str(), w.of(2).1), ("downloading", 1), "the pack is next");

    // An ordinary search for something better does not take it: most of the season is there.
    assert!(w.state.indexers.search_upgrade(11).await.unwrap().is_none());
    let pack = w.number("SELECT id FROM download WHERE for_rule = 2");
    let folder = w.pack_arrived(
        pack,
        &[("S01E01", &new), ("S01E02", &new), ("S01E03", &new), ("S01E04", &new), ("S01E05", &new)],
    );
    w.import(pack).await.unwrap();
    assert!(w.file_of(2) == bytes(&new));
    for good in [1, 3, 4] {
        assert!(w.file_of(good) == bytes(&plain), "episode {good} stays as it is");
    }
    assert_eq!(w.number("SELECT count(*) FROM media_file WHERE item_id = 15"), 0, "nobody met it");
    let (state, tries, note) = w.of(2);
    assert_eq!((state.as_str(), tries), ("solved", 1));
    assert!(note.contains("kept for 30 days"), "{note}");
    let (files, kept) = w.files_in(2);
    assert_eq!((files.len(), kept.len()), (4, 1));
    assert!(bytes(&kept[0]) == bytes(&vision) && !folder.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_pack_serves_several_episodes_and_is_refused_for_those_it_does_not_fit() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let (vision, plain) = (film(&w, "vision", "1920x1080", VISION_5), film(&w, "plain", "1920x1080", "x"));
    let new = film(&w, "new", "1920x1080", "new");
    w.series(&[&vision, &vision, &vision, &vision, &vision, &plain]).await;
    let bytes = |path: &Path| std::fs::read(path).unwrap();
    let packs = "SELECT count(*) FROM download WHERE for_rule = 2";

    // It is downloaded once. When the download fails, that is no try, and each may take it again.
    w.has(&[PACK]);
    w.search().await;
    let waiting = |n: i64| format!("SELECT count(*) = {n} FROM file_case WHERE state = 'downloading'");
    assert_eq!((w.number(packs), w.number(&waiting(5))), (1, 1));
    let first = w.number("SELECT id FROM download WHERE for_rule = 2");
    w.state.usenet.mark(first, "failed", Some("no peer")).unwrap();
    w.state.indexers.download_failed(first, "no peer", ar_indexers::Blame::Moment).unwrap();
    w.state.file_rules.work().await.unwrap();
    assert_eq!((w.of(1).0.as_str(), w.of(4).0.as_str(), w.of(4).1), ("searching", "searching", 0));
    w.db().write().execute("DELETE FROM blocklist WHERE rule_key IS NULL", []).unwrap();
    w.search().await;
    assert_eq!((w.number(packs), w.number(&waiting(5))), (2, 1));

    // A person keeps the first one: the pack goes on for the others.
    let file = w.number("SELECT id FROM media_file WHERE item_id = 11 AND deleted_at IS NULL");
    w.state.file_rules.keep(file).unwrap();
    assert_eq!(w.number("SELECT count(*) FROM job WHERE kind = 'cancel_download'"), 0);

    // The second is right, the third is Dolby Vision 5 again, the fourth is broken, the fifth is in one
    // file with the sixth, which no rule met.
    let pack = w.number("SELECT max(id) FROM download");
    let broken = broken(&new);
    let folder = w.pack_arrived(
        pack,
        &[("S01E01", &new), ("S01E02", &new), ("S01E03", &vision), ("S01E04", &broken), ("S01E05E06", &new)],
    );
    w.has(&[]);
    w.import(pack).await.unwrap();
    assert!(w.file_of(2) == bytes(&new) && w.file_of(6) == bytes(&plain));
    for old in [1, 3, 4, 5] {
        assert!(w.file_of(old) == bytes(&vision), "episode {old} stays");
    }
    assert_eq!((w.of(1).0.as_str(), w.of(2).0.as_str(), w.of(2).1), ("kept", "solved", 0));
    for (episode, why) in [(3, "Dolby Vision 5: "), (4, "reading it to its end gave an error"), (5, "in one file with")]
    {
        let (state, tries, note) = w.of(episode);
        assert_eq!((state.as_str(), tries), ("searching", 1), "episode {episode}");
        assert!(note.contains(why), "{note}");
    }
    assert!(!folder.exists() && w.files_in(2).1.len() == 1);
    let blocked =
        "SELECT count(*) FROM blocklist WHERE rule_key IS NOT NULL AND release_title LIKE '%PACK' AND item_id = ";
    let blocked: Vec<i64> = (11..=16).map(|item| w.number(&format!("{blocked}{item}"))).collect();
    assert_eq!(blocked, [0, 0, 1, 1, 1, 0]);

    // The same pack is not taken again for them, another one is; with nobody left who waits it is stopped.
    w.has(&[PACK]);
    w.search().await;
    assert_eq!(w.number(packs), 2);
    w.has(&[PACK, "Made.Up.Show.S01.2160p.BluRay.H.265-OTHER"]);
    w.search().await;
    assert_eq!((w.number(packs), w.number(&waiting(3))), (3, 1));
    w.switch(RULE, false, "replace").await;
    assert_eq!(w.number("SELECT count(*) FROM job WHERE kind = 'cancel_download'"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_that_lacks_the_episode_is_a_try_and_changes_nothing() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let (vision, plain) = (film(&w, "vision", "1920x1080", VISION_5), film(&w, "plain", "1920x1080", "x"));
    w.series(&[&plain, &vision, &vision, &plain]).await;
    w.has(&[PACK]);
    w.search().await;
    let pack = w.number("SELECT max(id) FROM download");

    // A torrent's list of files says so before anything is fetched, when it has none of them.
    let list = |episodes: &[i64]| -> Vec<String> {
        episodes.iter().map(|n| format!("Pack/Made.Up.Show.S01E0{n}.2160p.BluRay.H.265-PACK.mkv")).collect()
    };
    let lacks = |episodes: &[i64]| w.state.indexers.pack_lacks_episode(pack, &list(episodes)).unwrap();
    assert!(lacks(&[1, 4, 5]).is_some_and(|why| why.starts_with(ar_indexers::NO_FILE_FOR_EPISODE)));
    assert!(lacks(&[1, 3, 4]).is_none(), "one of the two is there");

    w.has(&[]);
    let folder = w.pack_arrived(pack, &[("S01E01", &plain), ("S01E04", &plain), ("S01E05", &plain)]);
    let why = w.import(pack).await.unwrap_err();
    assert_eq!(why, "The season pack holds no file for it.");
    for episode in [2, 3] {
        assert_eq!((w.of(episode).0.as_str(), w.of(episode).1), ("searching", 1));
        assert!(w.file_of(episode) == std::fs::read(&vision).unwrap());
    }
    assert!(!folder.exists() && w.files_in(2).1.is_empty() && w.files_in(2).0.len() == 4);

    // The same said by the list of files of another one.
    w.has(&["Made.Up.Show.S01.2160p.BluRay.H.265-OTHER"]);
    w.search().await;
    let other = w.number("SELECT max(id) FROM download");
    assert!(other > pack);
    w.state.usenet.mark(other, "failed", Some("lacks it")).unwrap();
    assert!(w.state.file_rules.pack_held_none(other).unwrap());
    assert_eq!((w.of(2).1, w.of(3).1), (2, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_that_is_a_little_shorter_waits_for_a_person() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let vision = film(&w, "vision", "1920x1080", VISION_5);
    let file = w.first(&vision).await;
    let (short, part) = (film_of(&w, "short", "1920x1080", "x", "5.5"), film_of(&w, "part", "1920x1080", "x", "5"));
    let short_vision = film_of(&w, "short-vision", "1920x1080", VISION_5, "5.5");
    let rules = &w.state.file_rules;
    let next = async |group: &str, film: &Path| {
        w.has(&[&format!("Made.Up.Film.2020.2160p.WEB-DL.H.265-{group}")]);
        let (download, _) = w.search().await.unwrap();
        w.arrived(download, film);
        (download, w.import(download).await.unwrap_err(), w.state.usenet.folder_of(download).unwrap().unwrap())
    };

    // A sixth is missing: it is refused, and its files go. So does one that has another fault as well.
    let (_, why, folder) = next("PART", &part).await;
    assert_eq!(why, "It has 0:05 minutes, the file there has 0:06.");
    assert!(!folder.exists() && w.case().unwrap().offer.is_none());
    assert!(rules.take_shorter(file).is_err());
    let (_, why, folder) = next("BAD", &short_vision).await;
    assert!(why.starts_with("Dolby Vision 5: ") && !folder.exists(), "{why}");
    w.db().write().execute("UPDATE file_case SET tries = 0", []).unwrap();

    // A twelfth is missing: nothing is replaced, the files stay, and the search goes on.
    let (offered, why, folder) = next("SHORT", &short).await;
    let case = w.case().unwrap();
    let offer = case.offer.unwrap();
    assert_eq!((case.state.as_str(), case.tries, offer.why == why), ("searching", 1, true));
    assert_eq!(
        (offer.release.as_str(), offer.whole, offer.pack, offer.episodes),
        ("Made.Up.Film.2020.2160p.WEB-DL.H.265-SHORT", true, false, 1)
    );
    assert!(offer.until > now() + 6 * 86_400);
    assert!(folder.exists() && rules.is_held(offered).unwrap() && w.films().1.is_empty());
    // The next one of the kind is not kept as well.
    let (later, _, other) = next("SHORT2", &short).await;
    assert!(!other.exists() && !rules.is_held(later).unwrap());
    assert_eq!(w.state.let_offers_go().await.unwrap(), 0);

    // While another is on its way it cannot be taken; after that it can, and it is checked like any other.
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-NEXT"]);
    let (on_its_way, _) = w.search().await.unwrap();
    assert!(
        rules.take_shorter(file).unwrap_err().to_string().contains("on its way") && w.case().unwrap().offer.is_none()
    );
    w.arrived(on_its_way, &part);
    w.import(on_its_way).await.unwrap_err();
    assert_eq!(w.case().unwrap().state, "given_up", "three were not right");
    assert_eq!(rules.take_shorter(file).unwrap(), 1);
    assert_eq!((w.case().unwrap().state.as_str(), w.case().unwrap().offer.is_none()), ("downloading", true));
    assert_eq!(w.number("SELECT count(*) FROM job WHERE kind = 'import_download'"), 1);
    assert_eq!(w.state.let_offers_go().await.unwrap(), 0);
    w.import(offered).await.unwrap();
    let (films, kept) = w.films();
    assert!(std::fs::read(&films[0]).unwrap() == std::fs::read(&short).unwrap());
    assert!(std::fs::read(&kept[0]).unwrap() == std::fs::read(&vision).unwrap());
    assert_eq!(w.case().unwrap().state, "solved");
    let blocked = "SELECT count(*) FROM blocklist WHERE release_title LIKE '%-SHORT'";
    assert_eq!(w.number(blocked), 0);
    w.state.let_offers_go().await.unwrap();
    assert!(!folder.exists() && w.number("SELECT count(*) FROM file_offer") == 0);
    assert_eq!(w.number("SELECT count(*) FROM download WHERE held = 1"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_files_of_an_offer_go_when_nobody_can_take_it_any_more() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let file = w.first(&film(&w, "vision", "1920x1080", VISION_5)).await;
    let short = film_of(&w, "short", "1920x1080", "x", "5.5");
    let offer = async |group: &str| {
        w.has(&[&format!("Made.Up.Film.2020.2160p.WEB-DL.H.265-{group}")]);
        let (download, _) = w.search().await.unwrap();
        w.arrived(download, &short);
        w.import(download).await.unwrap_err();
        let folder = w.state.usenet.folder_of(download).unwrap().unwrap();
        assert!(folder.exists() && w.case().unwrap().offer.is_some());
        folder
    };

    // After seven days.
    let folder = offer("A").await;
    w.db().write().execute("UPDATE file_offer SET created_at = created_at - 7 * 86400 + 60", []).unwrap();
    assert_eq!(w.state.let_offers_go().await.unwrap(), 0);
    w.db().write().execute("UPDATE file_offer SET created_at = created_at - 60", []).unwrap();
    assert_eq!(w.state.let_offers_go().await.unwrap(), 1);
    assert!(!folder.exists() && w.case().unwrap().offer.is_none());

    // When the file is kept. A torrent that seeds is left to the usual clean-up.
    let folder = offer("B").await;
    w.state.file_rules.keep(file).unwrap();
    let torrent = "UPDATE download SET protocol = 'torrent', seeding = 1 WHERE held = 1";
    w.db().write().execute(torrent, []).unwrap();
    let gone = w.state.file_rules.offers_over().unwrap();
    assert!(gone.len() == 1 && gone[0].torrent && gone[0].seeding && folder.exists());
    assert!(w.state.file_rules.offers_over().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn torrents_refused_for_some_minutes_before_the_update_can_be_taken() {
    let w = World::new().await;
    let conn = w.db().write();
    conn.execute_batch(
        "DROP TABLE file_offer; ALTER TABLE download DROP COLUMN held;
         INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (2, 'series', 1, 'Made Up Show', 'm', 1);
         INSERT INTO item (id, title_id, kind, season_number, episode_number, state, state_changed_at)
           SELECT 10 + value, 2, 'episode', 1, value, 'on_disk', 1 FROM json_each('[1,2,3,4,5]');
         INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at)
           SELECT id, id, 1, 'x' || id, 1, 1 FROM item WHERE title_id = 2;
         INSERT INTO download (id, item_id, protocol, name, state, seeding, for_rule, created_at) VALUES
           (50, 11, 'torrent', 'The.Pack', 'failed', 1, 2, 1), (51, 14, 'usenet', 'Gone', 'failed', 0, 1, 1);
         INSERT INTO file_case (id, media_file_id, item_id, rule_name, found, state, note, since, updated_at) VALUES
           (1, 11, 11, 'x', 'x', 'searching', 'The.Pack: It has 23 minutes, the file there has 25.', 1, 1),
           (2, 12, 12, 'x', 'x', 'given_up', 'The.Pack: It has 27 minutes, the file there has 28.', 1, 1),
           (3, 13, 13, 'x', 'x', 'searching', 'The.Pack: It has 20 minutes, the file there has 28.', 1, 1),
           (4, 14, 14, 'x', 'x', 'searching', 'Gone: It has 23 minutes, the file there has 25.', 1, 1),
           (5, 15, 15, 'x', 'x', 'searching', 'The.Pack: The season pack holds no file for it.', 1, 1);",
    )
    .unwrap();
    conn.execute_batch(include_str!("../../ar-db/migrations/0067_shorter_releases.sql")).unwrap();
    drop(conn);
    assert_eq!(w.number("SELECT count(*) FROM file_offer"), 2);
    assert_eq!(
        w.number("SELECT count(*) FROM file_offer WHERE case_id IN (1, 2) AND download_id = 50 AND whole = 1"),
        2
    );
    assert_eq!(w.number("SELECT held FROM download WHERE id = 50"), 1);
    let cases = w.state.file_rules.cases(Some(2), 10).unwrap();
    let offer = cases.iter().find(|c| c.item_id == 11).unwrap().offer.clone().unwrap();
    assert_eq!((offer.why.as_str(), offer.episodes), ("It has 23 minutes, the file there has 25.", 2));
    assert_eq!(w.state.let_offers_go().await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_whose_name_lacks_a_language_of_the_file_is_not_fetched() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let vision = spoken(&film(&w, "vision", "1920x1080", VISION_5), &["jpn", "eng"]);
    w.series(&[&vision, &vision, &film(&w, "plain", "1920x1080", "x")]).await;
    w.has(&[
        "Made.Up.Show.S01.ENGLISH.2160p.BluRay.H.265-PACK",
        "Made.Up.Show.S01E01.ENGLISH.2160p.WEB-DL.H.265-ONE",
        "Made.Up.Show.S01E02.English.German.2160p.WEB-DL.H.265-TWO",
    ]);
    w.search().await;
    assert_eq!((w.of(1).0.as_str(), w.of(2).0.as_str()), ("searching", "searching"));
    assert_eq!(w.number("SELECT count(*) FROM download WHERE for_rule > 0"), 0);

    // Both named, or only that there are several.
    w.has(&["Made.Up.Show.S01E01.Japanese.English.2160p.WEB-DL.H.265-A", "Made.Up.Show.S01.DUAL.2160p.BluRay.H.265-B"]);
    w.search().await;
    assert_eq!((w.of(1).0.as_str(), w.of(2).0.as_str()), ("downloading", "downloading"));
    let names = "SELECT count(*) FROM download WHERE for_rule > 0 AND (name LIKE '%-A' OR name LIKE '%-B')";
    assert_eq!(w.number(names), 2);
}

/// All of it at once: the list of files and the length by the import's own judge, a real torrent on this machine.
#[tokio::test(flavor = "multi_thread")]
async fn a_pack_is_judged_by_its_first_episodes_and_goes_on_when_a_person_takes_it() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    for (key, value) in [("torrents.listen_port", json!(seeder::free_port())), ("torrents.upnp", json!(false))] {
        w.state.settings.set(key, value).unwrap();
    }
    w.state.settings.set("torrents.trackers", json!("")).unwrap();
    w.state.judge_packs_early(w.importer.clone());
    w.switch(RULE, true, "replace").await;
    let (vision, plain) = (film(&w, "vision", "1920x1080", VISION_5), film(&w, "plain", "1920x1080", "x"));
    w.series(&[&plain, &vision, &vision, &vision]).await;
    let seeded = async |name: &str, film: &Path| {
        let folder = w.data.join("seeded").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        for n in 1..=5 {
            std::fs::copy(film, folder.join(format!("Made.Up.Show.S01E0{n}.2160p.BluRay.H.265-{name}.mp4"))).unwrap();
        }
        seeder::Seeder::new(&folder).await
    };
    let as_torrent = |torrent: &[u8]| {
        let id = w.number("SELECT max(id) FROM download");
        let conn = w.db().write();
        conn.execute(
            "UPDATE release SET torrent = ?1 WHERE id = (SELECT release_id FROM download WHERE id = ?2)",
            params![torrent, id],
        )
        .unwrap();
        conn.execute("UPDATE download SET protocol = 'torrent' WHERE id = ?1", [id]).unwrap();
        id
    };
    let one = std::fs::metadata(&plain).unwrap().len() as f64;

    // Dolby Vision 5 again: one episode says it for all of them.
    let seeder = seeded("AGAIN", &vision).await;
    w.has(&["Made.Up.Show.S01.2160p.BluRay.H.265-AGAIN"]);
    w.search().await;
    let id = as_torrent(&seeder.torrent);
    let outcome = w.state.torrents.run(id).await.unwrap();
    let ar_torrent::Outcome::Stopped { reason, offer: false } = outcome else {
        panic!("{outcome:?}, {} bytes fetched\n  {}", seeder.given(), w.all_there_is())
    };
    assert!(reason.starts_with("Dolby Vision 5: "), "{reason}");
    assert!((seeder.given() as f64) < one * 1.5, "one episode of five was fetched");
    assert!(w.state.file_rules.pack_stopped(id, &reason, false).unwrap());
    for episode in [2, 3, 4] {
        assert_eq!((w.of(episode).0.as_str(), w.of(episode).1), ("searching", 1));
    }

    // Each is a little shorter: two were fetched, and it is offered for the three.
    let short = film_of(&w, "short", "3840x2160", "x", "5.5");
    let seeder = seeded("SHORT", &short).await;
    w.has(&["Made.Up.Show.S01.2160p.BluRay.H.265-AGAIN", "Made.Up.Show.S01.2160p.BluRay.H.265-SHORT"]);
    w.search().await;
    let id = as_torrent(&seeder.torrent);
    let outcome = w.state.torrents.run(id).await.unwrap();
    let ar_torrent::Outcome::Stopped { reason, offer: true } = outcome else { panic!("{outcome:?}") };
    assert!((seeder.given() as f64) < one * 2.5, "two episodes of five were fetched");
    w.state.file_rules.pack_stopped(id, &reason, true).unwrap();
    let cases = w.state.file_rules.cases(Some(2), 10).unwrap();
    assert!(cases.iter().all(|c| c.offer.as_ref().is_some_and(|o| o.pack && !o.whole && o.episodes == 3)), "{cases:?}");

    // Taken, the rest comes, and the three are replaced.
    let file = w.number("SELECT id FROM media_file WHERE item_id = 13 AND deleted_at IS NULL");
    assert_eq!(w.state.file_rules.take_shorter(file).unwrap(), 3);
    assert_eq!(w.number("SELECT count(*) FROM job WHERE kind = 'torrent_download'"), 1);
    let outcome = w.state.torrents.run(id).await.unwrap();
    assert!(matches!(outcome, ar_torrent::Outcome::Ready { .. }), "{outcome:?}");
    w.state.torrents.mark(id, "importing", None).unwrap();
    w.import(id).await.unwrap();
    let new = std::fs::read(&short).unwrap();
    assert!([2, 3, 4].into_iter().all(|n| w.file_of(n) == new) && w.file_of(1) == std::fs::read(&plain).unwrap());
    assert!([2, 3, 4].into_iter().all(|n| w.of(n).0 == "solved"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_while_a_new_file_is_read_refuses_nothing() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    w.first(&film(&w, "vision", "3840x2160", VISION_5)).await;
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-TWO"]);
    let (download, _) = w.search().await.unwrap();
    w.arrived(download, &film(&w, "plain", "3840x2160", "x"));
    let file = w.state.usenet.folder_of(download).unwrap().unwrap().join("film.mp4");
    let waiting = "SELECT count(*) FROM job WHERE kind = 'prove_replacement' AND state = 'queued'";
    let before = w.number(waiting);
    w.state.streaming.stop_background();
    assert_eq!(w.state.file_rules.prove(download, &[(file, vec![1])]).await.unwrap(), 0);
    assert_eq!(w.number(waiting), before + 1, "it is read after the start");
    assert_eq!(w.number("SELECT count(*) FROM file_case WHERE proven_path IS NOT NULL"), 0);
    assert_eq!(w.case().unwrap().state, "downloading");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watched_episode_is_replaced_from_a_pack_and_stays_watched() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let (vision, plain) = (film(&w, "vision", "1920x1080", VISION_5), film(&w, "plain", "1920x1080", "x"));
    let new = film(&w, "new", "1920x1080", "new");
    w.series(&[&plain, &vision, &plain]).await;
    w.has(&[PACK]);
    w.search().await;
    // Somebody watches it while the pack comes.
    w.state.lifecycle.transition(12, ItemState::Watched, None).unwrap();
    let pack = w.number("SELECT max(id) FROM download WHERE for_rule = 2");
    w.pack_arrived(pack, &[("S01E01", &new), ("S01E02", &new), ("S01E03", &new)]);
    w.import(pack).await.unwrap();
    let bytes = |path: &Path| std::fs::read(path).unwrap();
    assert!(w.file_of(2) == bytes(&new) && w.file_of(1) == bytes(&plain) && w.file_of(3) == bytes(&plain));
    assert_eq!(w.state.lifecycle.item_state(12).unwrap(), ItemState::Watched);
    assert_eq!(w.of(2).0, "solved");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_with_two_episodes_in_one_file_is_read_once_and_comes_to_an_end() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let vision = film(&w, "vision", "1920x1080", VISION_5);
    let new = film(&w, "new", "1920x1080", "new");
    w.series(&[&vision, &vision, &vision]).await;
    // Both were met by the rule. The release of the one holds the other too.
    let download = w.download("Made.Up.Show.S01E02E03.1080p.WEB-DL.H.265-TWO", "");
    w.db()
        .write()
        .execute_batch(&format!(
            "UPDATE download SET item_id = 12, for_rule = 1 WHERE id = {download};
             UPDATE file_case SET state = 'downloading', download_id = {download} WHERE item_id = 12;"
        ))
        .unwrap();
    w.pack_arrived(download, &[("S01E02E03", &new)]);
    // The third is not to be replaced by it, so nothing is; the helper gives up when the same file is to be
    // read again and again.
    assert_eq!(w.import(download).await, Err("not wanted".into()));
    // Taken for both, it replaces both.
    let both = w.download("Made.Up.Show.S01E02E03.2160p.WEB-DL.H.265-THREE", "");
    w.db()
        .write()
        .execute_batch(&format!(
            "UPDATE download SET item_id = 12, for_rule = 2 WHERE id = {both};
             UPDATE file_case SET state = 'downloading', download_id = {both} WHERE item_id IN (12, 13);"
        ))
        .unwrap();
    w.pack_arrived(both, &[("S01E02E03", &new)]);
    w.import(both).await.unwrap();
    let bytes = |path: &Path| std::fs::read(path).unwrap();
    assert!(w.file_of(1) == bytes(&vision) && w.file_of(2) == bytes(&new) && w.file_of(3) == bytes(&new));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_with_a_missing_episode_and_one_a_rule_met_is_read_once() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.switch(RULE, true, "replace").await;
    let vision = film(&w, "vision", "1920x1080", VISION_5);
    let new = film(&w, "new", "3840x2160", "new");
    w.series(&[&vision, &vision, &vision]).await;
    w.state.lifecycle.transition(14, ItemState::Wanted, None).unwrap();
    w.state.lifecycle.transition(14, ItemState::Downloading, None).unwrap();
    // An ordinary search took it for the fourth, which is not there yet.
    let download = w.download("Made.Up.Show.S01E03E04.2160p.BluRay.H.265-TWO", "");
    w.db().write().execute("UPDATE download SET item_id = 14 WHERE id = ?1", [download]).unwrap();
    w.pack_arrived(download, &[("S01E03E04", &new)]);
    // The helper gives up when the file is read again and again.
    w.import(download).await.unwrap();
    let bytes = |path: &Path| std::fs::read(path).unwrap();
    assert!(w.file_of(3) == bytes(&new) && w.file_of(4) == bytes(&new) && w.file_of(2) == bytes(&vision));
}
