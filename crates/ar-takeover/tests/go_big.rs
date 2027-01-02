//! The Go over a library of some thousand small real files (docs/takeover.md, part 3): every byte, date, right and name
//! before it, after it and after it was undone; and the same while the server is killed again and again.

mod stand;
mod world;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use ar_db::rusqlite::params;
use ar_takeover::go::Only;
use serde_json::json;
use stand::*;
use world::*;

const EPISODES: i64 = 12;

/// How many films and shows, and how often the server is killed at least, each way.
#[derive(Clone, Copy)]
struct Size {
    films: i64,
    shows: i64,
    kills: usize,
    /// The files go into other libraries.
    into: bool,
}

impl Size {
    /// The list as it is when every file is copied, or none.
    async fn list(self, s: &mut Stand, copies: bool) {
        if self.into && copies {
            s.list = s.list_with(on_other_disks).await;
        } else if self.into {
            s.list = s.list_again().await;
        } else if copies {
            s.copies();
        }
    }
}

/// For every run of the tests.
const SMALL: Size = Size { films: 40, shows: 10, kills: 5, into: false };
/// Some thousand files. Takes minutes, so it is run by hand: `cargo test -p ar-takeover --test go_big -- --ignored`.
const BIG: Size = Size { films: 500, shows: 120, kills: 50, into: false };

/// Numbers that look random. The first is printed, so that a run can be done again.
struct Dice(u64);

impl Dice {
    fn new() -> Self {
        let first = std::env::var("AR_GO_DICE").ok().and_then(|n| n.parse().ok());
        let first = first.unwrap_or_else(|| UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64 | 1);
        println!("AR_GO_DICE={first}");
        Self(first)
    }

    fn below(&mut self, many: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % many
    }
}

/// A small file that is like no other, with a date and rights of its own.
fn written(path: &Path, n: u64) -> u64 {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let line = format!("{} {n}\n", path.display());
    let text = line.repeat(1 + (n % 40) as usize);
    std::fs::write(path, &text).unwrap();
    let date = UNIX_EPOCH + Duration::new(WRITTEN as u64 + n * 977, (n * 7_919 % 1_000_000_000) as u32);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(date).unwrap();
    #[cfg(unix)]
    if n.is_multiple_of(7) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    text.len() as u64
}

/// A name as people have them: also with an accent, in both ways of writing it, and with signs no disk likes.
fn name_of(kind: &str, n: i64) -> String {
    match n % 9 {
        0 => format!("Made Up: {kind} {n:04}?"),
        1 => format!("Erfundene K\u{f6}nigin {kind} {n:04}"),
        2 => format!("Invente\u{301} {kind} {n:04}"),
        _ => format!("Made Up {kind} {n:04}"),
    }
}

/// A household with a big library, all of it left alone, its list ready and nothing monitored any more.
async fn big(size: Size) -> World {
    let Size { films: many_films, shows: many_shows, into, .. } = size;
    let w = world().await;
    std::fs::remove_dir_all(&w.root).unwrap();
    let films = w.catalog.create_library("Films", "movie", "keep", 1).unwrap().id;
    let shows = w.catalog.create_library("Shows", "series", "keep", 1).unwrap().id;
    if into {
        w.catalog.create_library("Movies", "movie", "keep", 1).unwrap();
        w.catalog.create_library("TV", "series", "keep", 1).unwrap();
        let made = "INSERT INTO hands_off_library (library_id, at, made) VALUES (?1, 1, 1), (?2, 1, 1)";
        w.db.write().execute(made, [films, shows]).unwrap();
    }
    let (mut radarr, mut sonarr) = (Vec::new(), Vec::new());
    let mut n = 0;
    let mut lay = |path: String| {
        n += 1;
        written(&w.root.join(path), n)
    };
    {
        let mut conn = w.db.write();
        let tx = conn.transaction().unwrap();
        let title = |id: i64, kind: &str, library: i64, name: &str| {
            tx.execute(
                "INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at) VALUES (?1, ?2, ?3, ?4, ?4, 2001, 1)",
                params![id, kind, library, name],
            )
            .unwrap();
            let source = if kind == "movie" { "tmdb_movie" } else { "tvdb" };
            let value = (id + 50_000).to_string();
            tx.execute(
                "INSERT INTO external_id (title_id, source, value) VALUES (?1, ?2, ?3)",
                params![id, source, value],
            )
            .unwrap();
            tx.execute("INSERT INTO hands_off_title (title_id, at) VALUES (?1, 1)", [id]).unwrap();
        };
        let item = |title: i64, episode: Option<(i64, i64)>, state: &str| {
            let kind = if episode.is_some() { "episode" } else { "movie" };
            tx.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at)
                 VALUES (?1, ?2, ?3, ?4, 'A name', '2001-02-03', ?5, 1)",
                params![title, kind, episode.map(|e| e.0), episode.map(|e| e.1), state],
            )
            .unwrap();
            tx.last_insert_rowid()
        };
        let file = |item: i64, library: i64, path: &str, size: u64| {
            tx.execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, media_info, added_at)
                 VALUES (?1, ?2, ?3, ?4, 'WEB-1080p', 'Made.Up.1080p.WEB.H264-ONE',
                         '{\"videoCodec\":\"h264\",\"height\":1080,\"audioCodec\":\"aac\"}', 1)",
                params![item, library, path, size as i64],
            )
            .unwrap();
        };
        for id in 1..=many_films {
            let name = name_of("Film", id);
            title(id, "movie", films, &name);
            // Every eighth lies in no folder of its own.
            let base = match id % 8 {
                0 => format!("made.up.film.{id}.2001.1080p.WEB.H264-ONE"),
                _ => format!("made up {id:04}/made.up.film.{id}.2001.1080p.WEB.H264-ONE"),
            };
            let video = format!("{base}.mkv");
            file(item(id, None, "on_disk"), films, &video, lay(format!("Films/{video}")));
            lay(format!("Films/{base}.nfo"));
            lay(format!("Films/{base}.en.srt"));
            if id % 8 != 0 {
                lay(format!("Films/made up {id:04}/poster.jpg"));
            }
            radarr.push(json!({"id": id, "title": name, "tmdbId": id + 50_000, "monitored": true, "hasFile": true,
                               "rootFolderPath": "/movies"}));
        }
        for show in 1..=many_shows {
            let (id, name) = (many_films + show, name_of("Show", show));
            title(id, "series", shows, &name);
            for season in 1..=2 {
                let folder = format!("made up show {show}/S{season}");
                for number in 1..=EPISODES / 2 {
                    // The last one of a season is waited for, and the first two of some are one file.
                    let double = show % 5 == 0 && number <= 2;
                    let base = match double {
                        true => format!("{folder}/made.up.show.{show}.s{season:02}e01e02"),
                        false => format!("{folder}/made.up.show.{show}.s{season:02}e{number:02}"),
                    };
                    if number == EPISODES / 2 {
                        item(id, Some((season, number)), "not_on_disk");
                        continue;
                    }
                    let video = format!("{base}.mkv");
                    let size = match double && number == 2 {
                        true => std::fs::metadata(w.root.join(format!("Shows/{video}"))).unwrap().len(),
                        false => lay(format!("Shows/{video}")),
                    };
                    file(item(id, Some((season, number)), "on_disk"), shows, &video, size);
                    if !(double && number == 2) {
                        lay(format!("Shows/{base}.srt"));
                    }
                }
                lay(format!("Shows/{folder}/season.nfo"));
            }
            lay(format!("Shows/made up show {show}/tvshow.nfo"));
            lay(format!("Shows/made up show {show}/Extras/making of.mkv"));
            sonarr.push(
                json!({"id": show, "title": name, "tvdbId": id + 50_000, "seriesType": "standard", "monitored": true,
                "rootFolderPath": "/tv", "statistics": {"episodeFileCount": EPISODES - 2},
                "seasons": [{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": show % 2 == 0}]}),
            );
        }
        tx.commit().unwrap();
    }
    {
        let mut apps = w.fake.apps.lock().unwrap();
        (apps.radarr, apps.sonarr) = (radarr, sonarr);
    }
    list_of(&w, &[]).await;
    let_go(&w);
    w
}

/// Where each file is after the Go, as the list says it.
fn listed(s: &Stand) -> HashMap<String, String> {
    let conn = s.db().read().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT l.folder || '/' || path, coalesce(o.folder, l.folder) || '/' || coalesce(becomes, path)
               FROM takeover_list_entry e JOIN title t ON t.id = e.title_id
               JOIN takeover_list_title n ON n.title_id = e.title_id AND n.list_id = e.list_id
               JOIN library l ON l.id = n.library_id LEFT JOIN library o ON o.id = n.into_library
              WHERE e.list_id = (SELECT max(id) FROM takeover_list WHERE state = 'ready')",
        )
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
}

/// The disk as it has to be after the Go.
fn after_the_go(s: &Stand, before: &BTreeMap<String, About>) -> BTreeMap<String, About> {
    let listed = listed(s);
    assert_eq!(listed.len(), before.len(), "the list knows every file");
    let after: BTreeMap<String, About> =
        before.iter().map(|(path, about)| (listed[path].clone(), about.clone())).collect();
    assert_eq!(after.len(), before.len(), "no two get one name");
    after
}

fn same(is: &BTreeMap<String, About>, shall: &BTreeMap<String, About>, when: &str) {
    for (path, about) in shall {
        assert!(is.get(path) == Some(about), "{when}: {path} is not there, or another one");
    }
    let more: Vec<_> = is.keys().filter(|path| !shall.contains_key(*path)).take(10).collect();
    assert!(more.is_empty(), "{when}: {more:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_goes_and_comes_back_as_it_was() {
    goes_and_comes_back(SMALL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes minutes"]
async fn thousands_of_files_go_and_come_back_as_they_were() {
    goes_and_comes_back(BIG).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_goes_into_another_one_and_comes_back_as_it_was() {
    goes_and_comes_back(Size { into: true, ..SMALL }).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes minutes"]
async fn thousands_of_files_go_into_other_libraries_and_come_back_as_they_were() {
    goes_and_comes_back(Size { into: true, ..BIG }).await;
}

async fn goes_and_comes_back(size: Size) {
    let (w, titles) = (big(size).await, size.films + size.shows);
    for copies in [false, true] {
        let mut s = Stand::of(&w);
        size.list(&mut s, copies).await;
        let before = (s.disk(), s.folders(), s.known());
        let shall = after_the_go(&s, &before.0);
        let begun = Instant::now();
        let go = s.through(Only::Everything).await;
        println!("{} files, copies {copies}: {:.1} s", before.0.len(), begun.elapsed().as_secs_f64());
        assert_eq!((go.state.as_str(), go.titles.get("done")), ("done", Some(&titles)), "{:?}", go.titles);
        same(&s.disk(), &shall, "after the Go");
        s.nothing_is_lost();
        assert!(go.renamed > size.films + size.shows * (EPISODES - 2), "{}", go.renamed);
        let begun = Instant::now();
        let go = s.undone(go.id).await;
        println!("undone: {:.1} s", begun.elapsed().as_secs_f64());
        assert_eq!(go.titles.get("undone"), Some(&titles), "{:?}", go.titles);
        same(&s.disk(), &before.0, "after undoing it");
        lists_are_the_same(&s, &before.1, &before.2);
    }
}

// ----- the server as a process of its own -----------------------------------------------------

/// The server that is killed: a process of its own, begun by the test below. It starts as the real one does, and does
/// what there is to do.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "begun by another test"]
async fn the_server() {
    let Ok(dir) = std::env::var("AR_GO_DIR") else { return };
    let s = Stand::open(Path::new(&dir));
    s.go().recover().unwrap();
    s.nothing_is_lost();
    assert_eq!(s.services.lifecycle.forget_vanished_files().unwrap().gone, 0);
    s.go().work().await.unwrap();
}

fn server(dir: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["the_server", "--exact", "--ignored", "--nocapture"])
        .env("AR_GO_DIR", dir)
        .stdout(Stdio::null())
        .stderr(std::fs::File::options().create(true).append(true).open(dir.join("server.log")).unwrap())
        .spawn()
        .unwrap()
}

/// The folders and the files AlphaReign knows are those from before.
fn lists_are_the_same(s: &Stand, folders: &[String], known: &[String]) {
    for (is, was) in [(s.folders(), folders), (s.known(), known)] {
        let other: Vec<_> = is.iter().filter(|name| !was.contains(name)).take(10).collect();
        let lacks: Vec<_> = was.iter().filter(|name| !is.contains(name)).take(10).collect();
        assert!(other.is_empty() && lacks.is_empty(), "new: {other:?}, gone: {lacks:?}");
    }
}

/// What is in the files, and how often: no name matters.
fn bytes_of(disk: &BTreeMap<String, About>) -> HashMap<&[u8], usize> {
    let mut out = HashMap::new();
    for (bytes, _, _) in disk.values() {
        *out.entry(bytes.as_slice()).or_default() += 1;
    }
    out
}

/// Starts the server and kills it after a random while, until it came to the end by itself. Returns how often it was
/// killed. After each kill every file is still there.
async fn killed_until_through(dir: &Path, root: &Path, before: &BTreeMap<String, About>, dice: &mut Dice) -> usize {
    let mut kills = 0;
    let all = bytes_of(before);
    loop {
        let mut server = server(dir);
        let end = Instant::now() + Duration::from_millis(40 + dice.below(900));
        let left = loop {
            if let Some(status) = server.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() >= end {
                break None;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        };
        if let Some(status) = left {
            let log = std::fs::read_to_string(dir.join("server.log")).unwrap_or_default();
            assert!(status.success(), "after {kills} kills: {log}");
            return kills;
        }
        // On Unix this is kill -9: nothing in it runs any more.
        server.kill().unwrap();
        server.wait().unwrap();
        kills += 1;
        let disk = files_below(root);
        let now = bytes_of(&disk);
        assert!(all.iter().all(|(bytes, _)| now.contains_key(bytes)), "after {kills} kills a file is lost");
        assert!(disk.len() <= before.len() + 1, "after {kills} kills there are {} files", disk.len());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_killed_loses_nothing() {
    killed_at_any_moment(SMALL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes minutes"]
async fn a_server_that_is_killed_at_any_moment_loses_nothing() {
    killed_at_any_moment(BIG).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_killed_on_the_way_to_another_library_loses_nothing() {
    killed_at_any_moment(Size { into: true, ..SMALL }).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes minutes"]
async fn a_server_that_is_killed_at_any_moment_on_the_way_to_another_library_loses_nothing() {
    killed_at_any_moment(Size { into: true, ..BIG }).await;
}

async fn killed_at_any_moment(size: Size) {
    let (w, titles) = (big(size).await, size.films + size.shows);
    let mut dice = Dice::new();
    for copies in [false, true] {
        let mut s = Stand::of(&w);
        size.list(&mut s, copies).await;
        let (dir, root): (PathBuf, PathBuf) = (s.dir.clone(), s.root.clone());
        let before = (s.disk(), s.folders(), s.known());
        let shall = after_the_go(&s, &before.0);
        // What was asked for and which rules hold, without a kill.
        let rules = {
            let mut whole = Stand::of(&w);
            size.list(&mut whole, copies).await;
            whole.through(Only::Everything).await;
            whole.rules()
        };
        let (mut going, mut undoing) = (0, 0);
        while going < size.kills || undoing < size.kills {
            let go = s.press(Only::Everything).await;
            s.remove = false;
            drop(s);
            going += killed_until_through(&dir, &root, &before.0, &mut dice).await;
            s = Stand::open(&dir);
            s.remove = true;
            let is = s.goes().get(go).unwrap();
            assert_eq!(is.titles.get("done"), Some(&titles), "{is:?}");
            same(&s.disk(), &shall, "after the Go");
            s.nothing_is_lost();
            let is = s.rules();
            let (more, less): (Vec<_>, Vec<_>) = (
                is.iter().filter(|rule| !rules.contains(rule)).take(20).collect(),
                rules.iter().filter(|rule| !is.contains(rule)).take(20).collect(),
            );
            assert!(is == rules, "after {going} kills other rules than without: {more:#?} instead of {less:#?}");

            s.goes().undo(go, None).unwrap();
            s.remove = false;
            drop(s);
            undoing += killed_until_through(&dir, &root, &before.0, &mut dice).await;
            s = Stand::open(&dir);
            s.remove = true;
            same(&s.disk(), &before.0, "after undoing it");
            lists_are_the_same(&s, &before.1, &before.2);
            // What was undone needs a new list.
            s.list = s.list_again().await;
            size.list(&mut s, copies).await;
        }
        println!("copies {copies}: killed {going} times while going, {undoing} times while undoing");
    }
}

// ----- real disks -----------------------------------------------------------------------------

/// A small disk of its own, as a file. It goes when the test is over.
#[cfg(target_os = "macos")]
struct Disk {
    at: PathBuf,
}

#[cfg(target_os = "macos")]
impl Disk {
    fn new(image: &Path, at: &Path, mib: u64, system: &str) -> Self {
        std::fs::create_dir_all(at).unwrap();
        let run = |command: &mut Command| {
            let out = command.output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        let size = format!("{mib}m");
        run(Command::new("hdiutil").args(["create", "-size", &size, "-fs", system, "-volname", "argo"]).arg(image));
        run(Command::new("hdiutil").args(["attach", "-nobrowse", "-mountpoint"]).arg(at).arg(image));
        Self { at: at.to_path_buf() }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Disk {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil").args(["detach", "-force"]).arg(&self.at).output();
    }
}

/// An old folder is a disk of its own, and its films go into a library on another one: the list finds out by itself that
/// they are copied.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes a small disk: run by hand"]
async fn an_old_folder_on_a_real_other_disk() {
    for system in ["APFS", "ExFAT"] {
        let w = big(Size { films: 16, shows: 2, into: true, ..SMALL }).await;
        let (films, aside) = (w.root.join("Films"), w.root.with_file_name("aside"));
        std::fs::rename(&films, &aside).unwrap();
        let _disk = Disk::new(&w.root.with_file_name("films.dmg"), &films, 40, system);
        copy_folder(&aside, &films);
        let mut s = Stand::open_at(w.db.path(), &w.root);
        s.list = s.list_again().await;
        let list = ar_takeover::list::Lists::new(w.db.clone()).get(s.list).unwrap().summary.unwrap();
        let how: BTreeMap<_, _> =
            list.folders.iter().map(|f| (f.library.as_str(), f.how.as_deref().unwrap())).collect();
        assert_eq!(how, BTreeMap::from([("Films", "copied"), ("Shows", "renamed")]));
        assert_eq!(list.copies.len(), 1);
        println!("{system}: {:?}", list.copies);
        assert!(list.copies[0].needs == list.copies[0].bytes && list.copies[0].free.is_some());
        // What the system itself keeps on a disk, and what ExFAT makes of rights, is not the matter here.
        let files = || {
            let all = files_below(&w.root).into_iter().filter(|(path, _)| !path.contains("/."));
            all.map(|(path, (bytes, date, _))| (path, (bytes, date / 1_000_000_000))).collect::<BTreeMap<_, _>>()
        };
        let before = files();
        let go = s.through(Only::Everything).await;
        assert_eq!(go.titles.get("done"), Some(&18), "{system}: {:?}", s.titles(go.id));
        let after = files();
        assert!(after.keys().all(|path| path.starts_with("Movies/") || path.starts_with("TV/")), "{:?}", after.keys());
        assert_eq!(after.len(), before.len());
        s.nothing_is_lost();
        let go = s.undone(go.id).await;
        assert_eq!(go.titles.get("undone"), Some(&18), "{system}: {:?}", s.titles(go.id));
        assert!(files() == before, "{system}");
    }
}

/// The films of a library lie on a second disk that a link in its folder leads to, and get their names on the first. Then the same with
/// a first disk that is full: nothing is lost, it pauses, and goes on when there is room.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes two small disks: run by hand"]
async fn a_real_other_disk_and_a_full_one() {
    for system in ["APFS", "HFS+", "ExFAT"] {
        let w = world().await;
        std::fs::remove_dir_all(&w.root).unwrap();
        let data = w.db.path().parent().unwrap().to_path_buf();
        // No disk may be hung into another one here, so a link leads to the second.
        let (one, two) = (w.root.join("Films"), data.join("second"));
        let _one = Disk::new(&data.join("one.dmg"), &one, 40, system);
        let _two = Disk::new(&data.join("two.dmg"), &two, 40, "APFS");
        std::os::unix::fs::symlink(&two, one.join("second")).unwrap_or_else(|error| println!("no link: {error}"));
        // Eight films of 2 MiB, all of them loose on the second disk.
        let library = w.catalog.create_library("Films", "movie", "keep", 1).unwrap().id;
        for id in 1..=8 {
            let path = format!("second/made.up.film.{id}.mkv");
            let bytes: Vec<u8> = (0..2 * MIB).map(|at| (at * id as u64 % 251) as u8).collect();
            std::fs::write(one.join(&path), &bytes).unwrap();
            let date = UNIX_EPOCH + Duration::new(WRITTEN as u64, 0);
            std::fs::File::options().write(true).open(one.join(&path)).unwrap().set_modified(date).unwrap();
            let conn = w.db.write();
            conn.execute(
                "INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at) VALUES (?1, 'movie', ?2, ?3, ?3, 2001, 1)",
                params![id, library, format!("Made Up Film {id}")],
            )
            .unwrap();
            conn.execute("INSERT INTO hands_off_title (title_id, at) VALUES (?1, 1)", [id]).unwrap();
            conn.execute(
                "INSERT INTO item (title_id, kind, name, state, state_changed_at) VALUES (?1, 'movie', 'A name', 'on_disk', 1)",
                [id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at) VALUES (?1, ?2, ?3, ?4, 'WEB-1080p', 1)",
                params![conn.last_insert_rowid(), library, path, bytes.len() as i64],
            )
            .unwrap();
        }
        {
            let mut apps = w.fake.apps.lock().unwrap();
            (apps.radarr, apps.sonarr) = (Vec::new(), Vec::new());
        }
        w.settings.set("storage.min_free_gb", json!(0)).unwrap();
        list_of(&w, &[]).await;
        let s = Stand::open_at(w.db.path(), &w.root);
        let videos = || {
            let mut disk = files_below(&w.root);
            disk.extend(files_below(&two).into_iter().map(|(path, about)| (format!("Films/second/{path}"), about)));
            disk.retain(|path, _| path.ends_with(".mkv") && !path.contains("/._"));
            disk
        };
        let before = videos();
        assert_eq!(before.len(), 8);

        // The first disk has room for about three.
        let filler = one.join("filler.bin");
        {
            use std::io::Write;
            let mut filler = std::fs::File::create(&filler).unwrap();
            while free_room(&one) > 7 * MIB {
                filler.write_all(&[7; MIB as usize / 2]).unwrap();
                filler.sync_all().unwrap();
            }
        }
        let go = s.press(Only::Everything).await;
        // The room is measured before each title. Say that there is enough, so that the disk itself refuses.
        s.go().with_room(std::sync::Arc::new(|_| Some(u64::MAX / 2))).work().await.unwrap();
        let is = s.goes().get(go).unwrap();
        println!("{system}: {is:?}");
        assert_eq!(is.state, "paused", "{is:?}");
        assert!(is.why.as_ref().unwrap().contains("no room"), "{is:?}");
        let half = videos();
        assert_eq!(half.len(), 8, "{:?}", half.keys());
        s.nothing_is_lost();
        // As long as there is none it pauses again, at the same title.
        s.go().resume(go, &[]).await.unwrap();
        s.go().work().await.unwrap();
        assert_eq!(s.goes().get(go).unwrap().state, "paused");
        assert_eq!(videos().len(), 8);

        std::fs::remove_file(&filler).unwrap();
        s.go().resume(go, &[]).await.unwrap();
        s.go().work().await.unwrap();
        let is = s.goes().get(go).unwrap();
        assert_eq!((is.state.as_str(), is.titles.get("done")), ("done", Some(&8)), "{is:?}");
        let after = videos();
        let listed = listed(&s);
        for (path, about) in &before {
            let (bytes, date, _) = &after[&listed[path]];
            assert!(bytes == &about.0, "{path}");
            assert_eq!(date, &about.1, "{path}");
        }
        assert!(after.keys().all(|path| !path.contains("second/")), "{:?}", after.keys());
        s.nothing_is_lost();
        s.undone(go).await;
        let back = videos();
        assert_eq!(back.len(), 8);
        for (path, about) in &before {
            assert!(back[path].0 == about.0 && back[path].1 == about.1, "{path}");
        }
        assert!(!files_below(&w.root).keys().any(|path| path.contains(".alphareign-moving")));
    }
}

#[cfg(target_os = "macos")]
fn free_room(folder: &Path) -> u64 {
    let out = Command::new("df").arg("-k").arg(folder).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().nth(1).unwrap().split_whitespace().nth(3).unwrap().parse::<u64>().unwrap() * 1024
}
