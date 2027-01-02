//! A made-up household whose list is ready, and copies of it: each test carries the list out on a copy of its own.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use ar_db::Db;
use ar_db::rusqlite::params;
use ar_takeover::TakeoverError;
use ar_takeover::go::{Go, GoTitle, GoView, Goes, Only, Point, Pressed};
use ar_takeover::into::Way;
use ar_takeover::list::{Choices, List, ListMaker, Lists, Services, Side};
use serde_json::json;

use crate::world::*;

/// Beside the video, with its name; beside it without; and in a folder of its own.
pub const SUBTITLE: &str = "Invented Show/Season 01/Invented.Show.S01E01.720p.WEB.x264-GRP.en.srt";
pub const SEASON: &str = "Invented Show/Season 01/season.nfo";
pub const POSTER: &str = "Made Up Film (2005)/made.up.film-poster.jpg";
pub const FOLDER: &str = "Made Up Film (2005)/folder.jpg";
pub const EXTRA: &str = "Invented Show/Extras/Making Of.mkv";

/// In no folder of its own, and a file of two episodes.
pub const LOOSE: &str = "Named.Film.2010.1080p.WEB.x264-GRP.mkv";
pub const LOOSE_NFO: &str = "Named.Film.2010.1080p.WEB.x264-GRP.nfo";
pub const DOUBLE: &str = "Invented Show/Season 02/Invented.Show.S02E01E02.720p.WEB.x264-GRP.mkv";

/// A file on the disk: what is in it, its date in nanoseconds, and its rights.
pub type About = (Vec<u8>, i128, u32);

pub struct Stand {
    pub dir: PathBuf,
    pub root: PathBuf,
    pub services: Services,
    pub sam: i64,
    pub list: i64,
    pub remove: bool,
}

fn rights(meta: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&meta.permissions());
    #[cfg(not(unix))]
    u32::from(meta.permissions().readonly())
}

/// Every file below a folder, byte by byte.
pub fn files_below(root: &Path) -> BTreeMap<String, About> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, About>) {
        for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
            let path = entry.path();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                walk(root, &path, out);
                continue;
            }
            let bytes = match meta.is_symlink() {
                true => std::fs::read_link(&path).unwrap().to_string_lossy().into_owned().into_bytes(),
                false => std::fs::read(&path).unwrap_or_default(),
            };
            let date = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_nanos() as i128;
            let name = path.strip_prefix(root).unwrap().to_str().unwrap().to_string();
            out.insert(name, (bytes, date, rights(&meta)));
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// A small file with its own name in it, written in 2019 at an odd moment.
pub fn small(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("This is {}", path.file_name().unwrap().to_string_lossy())).unwrap();
    let date = UNIX_EPOCH + Duration::new(WRITTEN as u64, 120_340_000 + path.as_os_str().len() as u32 * 1000);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(date).unwrap();
}

/// Nothing is monitored any more, as the page asks for.
pub fn let_go(w: &World) {
    let mut apps = w.fake.apps.lock().unwrap();
    let Apps { radarr, sonarr, .. } = &mut *apps;
    for title in radarr.iter_mut().chain(sonarr) {
        title["monitored"] = json!(false);
    }
}

pub fn monitored(w: &World, radarr: usize) {
    w.fake.apps.lock().unwrap().radarr[radarr]["monitored"] = json!(true);
}

/// The household with small files and what lies beside them, imported. Sonarr waits for season 1.
pub async fn household() -> World {
    let w = not_imported().await;
    w.import().await;
    w
}

/// The same before the import.
pub async fn not_imported() -> World {
    let w = world().await;
    for path in [FILM, FILM2, LOOSE, LOOSE_NFO] {
        small(&w.root.join("Films").join(path));
    }
    for path in [E1, E2, DOUBLE, SUBTITLE, SEASON, EXTRA] {
        small(&w.root.join("Shows").join(path));
    }
    for path in [POSTER, FOLDER] {
        small(&w.root.join("Films").join(path));
    }
    {
        let mut apps = w.fake.apps.lock().unwrap();
        let mut loose = radarr_movie(104, "Named Film", Some(LOOSE));
        loose["movieFile"]["size"] = json!(std::fs::metadata(w.root.join("Films").join(LOOSE)).unwrap().len());
        apps.radarr.push(loose);
        let (mut files, mut episodes) = sonarr_files(&[(1, 1, E1), (1, 2, E2), (2, 1, DOUBLE), (2, 2, DOUBLE)]);
        files.pop();
        episodes[3]["episodeFileId"] = json!(3);
        apps.episode_files.insert(1, files);
        apps.episodes.insert(1, episodes);
        apps.sonarr[0]["seasons"] =
            json!([{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": false}]);
    }
    w
}

/// As if every folder were on a disk of its own, with room for everything.
pub fn on_other_disks(maker: ListMaker) -> ListMaker {
    maker.with_disks(Arc::new(|_, _| Way::Copied), Arc::new(|_| None))
}

pub async fn list_of(w: &World, choices: &[(&str, Side)]) -> List {
    let lists = Lists::new(w.db.clone());
    let choices: Choices = choices.iter().map(|(key, side)| (key.to_string(), *side)).collect();
    let begun = lists.begin(w.sam, &choices).unwrap();
    let data_dir = w.db.path().parent().unwrap().to_path_buf();
    let list = ListMaker::new(w.db.clone(), &data_dir, &w.root).work(begun.id).await.unwrap();
    assert_eq!(list.state, "ready", "{:?}", list.error);
    list
}

pub fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let (old, new) = (entry.path(), to.join(entry.file_name()));
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            copy_folder(&old, &new);
            std::fs::set_permissions(&new, meta.permissions()).unwrap();
        } else {
            std::fs::copy(&old, &new).unwrap();
            std::fs::File::options().write(true).open(&new).unwrap().set_modified(meta.modified().unwrap()).unwrap();
        }
    }
}

impl Stand {
    /// A copy of the household as it is now, with its newest list.
    pub fn of(w: &World) -> Self {
        static MANY: AtomicU32 = AtomicU32::new(0);
        let many = MANY.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ar-go-{}-{many}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        w.db.copy_closed(&dir.join("alphareign.db")).unwrap();
        copy_folder(&w.root, &dir.join("media"));
        let mut stand = Self::open(&dir);
        stand.remove = true;
        stand
    }

    /// As the server opens it when it starts.
    pub fn open(dir: &Path) -> Self {
        Self::open_at(&dir.join("alphareign.db"), &dir.join("media"))
    }

    pub fn open_at(db: &Path, root: &Path) -> Self {
        let (dir, db) = (db.parent().unwrap(), Db::open(db).unwrap());
        let (list, sam) = {
            let conn = db.read().unwrap();
            let newest = "SELECT coalesce(max(id), 0) FROM takeover_list WHERE state = 'ready'";
            let sam = "SELECT id FROM user WHERE username = 'sam'";
            (conn.query_row(newest, [], |r| r.get(0)).unwrap(), conn.query_row(sam, [], |r| r.get(0)).unwrap())
        };
        let services = Services::without_workers(db, dir, root).unwrap();
        Self { dir: dir.to_path_buf(), root: root.to_path_buf(), services, sam, list, remove: false }
    }

    pub fn db(&self) -> &Db {
        &self.services.db
    }

    pub fn go(&self) -> Go {
        Go::new(self.services.clone())
    }

    pub fn goes(&self) -> Goes {
        Goes::new(self.db().clone())
    }

    /// Press Go, and answer with its id.
    pub async fn press(&self, only: Only) -> i64 {
        match self.go().begin(self.sam, self.list, only, &[]).await.unwrap() {
            Pressed::Begun { id } => id,
            Pressed::Refused { apps } => panic!("refused: {apps:?}"),
        }
    }

    /// Make the list once more, on a copy.
    pub async fn list_again(&self) -> i64 {
        self.list_with(|maker| maker).await
    }

    pub async fn list_with(&self, disks: impl FnOnce(ListMaker) -> ListMaker) -> i64 {
        let begun = Lists::new(self.db().clone()).begin(self.sam, &Default::default()).unwrap();
        let maker = disks(ListMaker::new(self.db().clone(), &self.dir, &self.root));
        let list = maker.work(begun.id).await.unwrap();
        assert_eq!(list.state, "ready", "{:?}", list.error);
        list.id
    }

    /// Press Go, and carry it out.
    pub async fn through(&self, only: Only) -> GoView {
        let id = self.press(only).await;
        self.go().work().await.unwrap();
        self.goes().get(id).unwrap()
    }

    /// Undo all of a Go.
    pub async fn undone(&self, go: i64) -> GoView {
        self.goes().undo(go, None).unwrap();
        self.go().work().await.unwrap();
        self.goes().get(go).unwrap()
    }

    pub fn titles(&self, go: i64) -> Vec<GoTitle> {
        self.goes().titles(go, None, 0, 500).unwrap()
    }

    /// The state of a title and what is said about it.
    pub fn said(&self, go: i64, name: &str) -> (String, String) {
        let titles = self.titles(go);
        let title = titles.iter().find(|t| t.title.starts_with(name)).unwrap_or_else(|| panic!("{name}: {titles:?}"));
        (title.state.clone(), title.why.clone().unwrap_or_default())
    }

    pub fn disk(&self) -> BTreeMap<String, About> {
        files_below(&self.root)
    }

    /// Every folder, also an empty one.
    pub fn folders(&self) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
                if entry.file_type().unwrap().is_dir() {
                    out.push(entry.path().strip_prefix(root).unwrap().to_str().unwrap().to_string());
                    walk(root, &entry.path(), out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &self.root, &mut out);
        out.sort();
        out
    }

    pub fn rows(&self, sql: &str) -> Vec<String> {
        let conn = self.db().read().unwrap();
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    /// The files AlphaReign knows, as paths in the media folder.
    pub fn known(&self) -> Vec<String> {
        self.rows(
            "SELECT DISTINCT l.folder || '/' || f.path FROM media_file f JOIN library l ON l.id = f.library_id
              WHERE f.deleted_at IS NULL ORDER BY 1",
        )
    }

    /// What decides about the files: where they are, their rules, what is left alone, and what is asked for.
    pub fn rules(&self) -> Vec<String> {
        let mut all = self.rows(
            "SELECT 'file ' || f.id || ' ' || f.library_id || ' ' || f.path || ' ' || f.added_at || ' ' || coalesce(f.deleted_at, '-')
               FROM media_file f ORDER BY f.id",
        );
        all.extend(self.rows(
            "SELECT 'title ' || id || ' ' || coalesce(p.name, '-') || ' ' || coalesce(retention, '-') FROM title t
               LEFT JOIN (SELECT id AS pid, name FROM quality_profile) p ON p.pid = t.quality_profile_id ORDER BY id",
        ));
        all.extend(self.rows("SELECT 'item ' || id || ' ' || state FROM item ORDER BY id"));
        all.extend(self.rows("SELECT 'left alone ' || title_id || ' ' || at FROM hands_off_title ORDER BY title_id"));
        all.extend(
            self.rows("SELECT 'left alone, item ' || item_id || ' ' || at FROM hands_off_item ORDER BY item_id"),
        );
        all.extend(self.rows(
            "SELECT 'asked ' || r.title_id || ' by ' || r.user_id || ' ' || count(*) || ' ' ||
                    (SELECT count(*) FROM request_item i WHERE i.request_id = max(r.id))
               FROM request r WHERE r.state IN ('active', 'pending') GROUP BY r.title_id, r.user_id ORDER BY r.title_id",
        ));
        all
    }

    pub fn count(&self, sql: &str) -> i64 {
        self.db().read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// What is in the database is on the disk.
    pub fn nothing_is_lost(&self) {
        for path in self.known() {
            assert!(self.root.join(&path).is_file(), "{path} is known and not there");
        }
    }

    /// As if every file went to another disk.
    pub fn copies(&self) {
        self.db().write().execute("UPDATE takeover_list_step SET copies = 1 WHERE kind = 'file'", params![]).unwrap();
    }
}

pub const POINTS: &[Point] = &[
    Point::Noted,
    Point::FolderMade,
    Point::Renamed,
    Point::Written,
    Point::AllSteps,
    Point::Moved,
    Point::Ruled,
    Point::Freed,
    Point::AllFree,
    Point::Asked,
    Point::LastDone,
    Point::PartCopied,
    Point::Copied,
    Point::CopyNamed,
    Point::CopyWritten,
    Point::OldRemoved,
    Point::HandsOffAgain,
    Point::AllBack,
];

/// Carry out what waits, and break off when a point is reached for the nth time. Returns whether it was.
pub async fn broken_at(s: &Stand, point: Point, nth: usize) -> bool {
    let many = Arc::new(AtomicUsize::new(0));
    let seen = many.clone();
    let hook = Arc::new(move |at: Point| at == point && seen.fetch_add(1, Ordering::SeqCst) + 1 == nth);
    match s.go().with_hook(hook).work().await {
        Err(TakeoverError::BrokenOff) => true,
        Ok(_) => false,
        Err(error) => panic!("{point:?} {nth}: {error}"),
    }
}

/// The server starts again: first the disk is looked at, then the files are looked for, then the job goes on.
pub async fn start_again(s: Stand) -> Stand {
    let dir = s.dir.clone();
    std::mem::forget(s);
    let mut s = Stand::open(&dir);
    s.remove = true;
    s.go().recover().unwrap();
    s.nothing_is_lost();
    let report = s.services.lifecycle.forget_vanished_files().unwrap();
    assert_eq!(report.gone, 0);
    s.go().work().await.unwrap();
    s
}

/// Break off at every point there is, forwards and with an undo, and go on: it ends as it does without a kill.
/// `tried`: how often each point was reached.
pub async fn survives(make: impl Fn() -> Stand, tried: &mut BTreeMap<String, usize>) {
    let whole = make();
    let old = (whole.disk(), whole.folders());
    let go = whole.through(Only::Everything).await;
    let many = go.titles["done"];
    let new = (whole.disk(), whole.folders(), whole.rules());
    whole.undone(go.id).await;
    let back = (whole.disk(), whole.folders(), whole.rules());
    assert_eq!((&back.0, &back.1), (&old.0, &old.1));
    for undo in [false, true] {
        for point in POINTS {
            for nth in 1.. {
                let s = make();
                let go = s.press(Only::Everything).await;
                if undo {
                    s.go().work().await.unwrap();
                    s.goes().undo(go, None).unwrap();
                }
                if !broken_at(&s, *point, nth).await {
                    break;
                }
                *tried.entry(format!("{point:?}")).or_insert(0) += 1;
                let s = start_again(s).await;
                let at = format!("{point:?} {nth}, undo {undo}");
                let is = s.goes().get(go).unwrap();
                assert_eq!(is.titles.get(if undo { "undone" } else { "done" }), Some(&many), "{at}: {is:?}");
                let (disk, folders, rules) = if undo { &back } else { &new };
                assert!(s.disk() == *disk, "{at}: {:#?}", s.disk().keys());
                assert_eq!(&s.folders(), folders, "{at}");
                assert_eq!(&s.rules(), rules, "{at}");
                s.nothing_is_lost();
            }
        }
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        if self.remove {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}
