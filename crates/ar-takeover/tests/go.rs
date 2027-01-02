//! The Go (docs/takeover.md, part 3): a test for each rule, and a break at each point.

mod stand;
mod world;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ar_takeover::TakeoverError;
use ar_takeover::go::{Only, Point, Pressed};
use ar_takeover::list::{Lists, Side};
use serde_json::json;
use stand::*;
use world::*;

/// Where each file of the household is after the Go.
fn expected() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([
        (
            "Films/Invented Film (1999)/Invented.Film.1999.1080p.BluRay.x264-GRP.mkv",
            "Films/Invented Film (1999)/Invented Film (1999) Bluray-1080p.mkv",
        ),
        ("Films/Made Up Film (2005)/made.up.film.mkv", "Films/Made Up Film (2005)/Made Up Film (2005).mkv"),
        (
            "Films/Made Up Film (2005)/made.up.film-poster.jpg",
            "Films/Made Up Film (2005)/Made Up Film (2005)-poster.jpg",
        ),
        ("Films/Made Up Film (2005)/folder.jpg", "Films/Made Up Film (2005)/folder.jpg"),
        (
            "Shows/Invented Show/Season 01/Invented.Show.S01E01.720p.WEB.x264-GRP.mkv",
            "Shows/Invented Show (2015)/Season 01/Invented Show (2015) - S01E01 - Part 1 WEB-720p.mkv",
        ),
        (
            "Shows/Invented Show/Season 01/Invented.Show.S01E01.720p.WEB.x264-GRP.en.srt",
            "Shows/Invented Show (2015)/Season 01/Invented Show (2015) - S01E01 - Part 1 WEB-720p.en.srt",
        ),
        (
            "Shows/Invented Show/Season 01/Invented.Show.S01E02.720p.WEB.x264-GRP.mkv",
            "Shows/Invented Show (2015)/Season 01/Invented Show (2015) - S01E02 - Part 2 WEB-720p.mkv",
        ),
        ("Shows/Invented Show/Season 01/season.nfo", "Shows/Invented Show (2015)/Season 01/season.nfo"),
        ("Films/Named.Film.2010.1080p.WEB.x264-GRP.mkv", "Films/Named Film (2010)/Named Film (2010) WEB-1080p.mkv"),
        ("Films/Named.Film.2010.1080p.WEB.x264-GRP.nfo", "Films/Named Film (2010)/Named Film (2010) WEB-1080p.nfo"),
        (
            "Shows/Invented Show/Season 02/Invented.Show.S02E01E02.720p.WEB.x264-GRP.mkv",
            "Shows/Invented Show (2015)/Season 02/Invented Show (2015) - S02E01-E02 WEB-720p.mkv",
        ),
        ("Shows/Invented Show/Extras/Making Of.mkv", "Shows/Invented Show (2015)/Extras/Making Of.mkv"),
    ])
}

/// Ready for a Go: imported, listed, and nothing monitored any more.
async fn ready() -> World {
    let w = household().await;
    list_of(&w, &[]).await;
    let_go(&w);
    w
}

#[tokio::test(flavor = "multi_thread")]
async fn the_go_does_what_the_list_says() {
    let w = ready().await;
    let s = Stand::of(&w);
    let (before, rules) = (s.disk(), s.rules());
    let go = s.through(Only::Everything).await;
    assert_eq!((go.state.as_str(), go.titles["done"], go.renamed), ("done", 5, 9));
    // Every byte, date and right is as before, under the name of the list, and nothing else is there.
    let after = s.disk();
    let names = expected();
    assert_eq!(after.len(), before.len(), "{:#?}", after.keys());
    for (path, about) in &before {
        assert!(after.contains_key(names[path.as_str()]), "{path}: {:#?}", after.keys());
        assert_eq!(after.get(names[path.as_str()]), Some(about), "{path}");
    }
    let conn = s.db().read().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT l.folder || '/' || path, l.folder || '/' || coalesce(becomes, path) FROM takeover_list_entry e
                   JOIN title t ON t.id = e.title_id JOIN library l ON l.id = t.library_id",
        )
        .unwrap();
    let listed: BTreeMap<String, String> =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(listed, names.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect());
    s.nothing_is_lost();
    // Both episodes of the one file know where it is.
    assert_eq!(s.count("SELECT count(*) FROM media_file WHERE path LIKE '%/Season 02/% - S02E01-E02 %'"), 2);
    // Nothing is left alone, and what the apps waited for is asked for.
    let now = s.rules();
    assert!(!now.iter().any(|line| line.starts_with("left alone")), "{now:#?}");
    assert_eq!(now.iter().filter(|line| line.starts_with("asked")).count(), 5);
    assert_eq!(s.count("SELECT count(*) FROM item WHERE state = 'wanted'"), 2);
    assert!(rules.iter().all(|line| !line.starts_with("asked")));
    // The media servers are asked to look again, once for a library.
    assert_eq!(s.count("SELECT count(*) FROM job WHERE kind = 'library_changed' AND state = 'queued'"), 2);
    // The apps were only read.
    assert!(w.fake.seen.lock().unwrap().iter().all(|request| request.starts_with("GET ")));
}

const POINTS: &[Point] = &[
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
async fn broken_at(s: &Stand, point: Point, nth: usize) -> bool {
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
async fn start_again(s: Stand) -> Stand {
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

#[tokio::test(flavor = "multi_thread")]
async fn every_point_survives_a_kill() {
    let w = ready().await;
    let mut tried = BTreeMap::new();
    for copies in [false, true] {
        // How it is without a kill.
        let whole = Stand::of(&w);
        if copies {
            whole.copies();
        }
        let old = (whole.disk(), whole.folders());
        let go = whole.through(Only::Everything).await.id;
        let new = (whole.disk(), whole.folders(), whole.rules());
        whole.undone(go).await;
        let back = (whole.disk(), whole.folders(), whole.rules());
        assert_eq!((&back.0, &back.1), (&old.0, &old.1));
        for undo in [false, true] {
            for point in POINTS {
                for nth in 1.. {
                    let s = Stand::of(&w);
                    if copies {
                        s.copies();
                    }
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
                    let at = format!("{point:?} {nth}, copies {copies}, undo {undo}");
                    let is = s.goes().get(go).unwrap();
                    assert_eq!(is.titles.get(if undo { "undone" } else { "done" }), Some(&5), "{at}: {is:?}");
                    let (disk, folders, rules) = if undo { &back } else { &new };
                    assert!(s.disk() == *disk, "{at}: {:#?}", s.disk().keys());
                    assert_eq!(&s.folders(), folders, "{at}");
                    assert_eq!(&s.rules(), rules, "{at}");
                    s.nothing_is_lost();
                }
            }
        }
    }
    // Each was reached, most of them more than once.
    assert_eq!(tried.len(), POINTS.len(), "{tried:?}");
    println!("{tried:?}");
}

/// Press Go for everything on a changed copy: which title is held back, and why. The others are through.
async fn held(w: &World, name: &str, change: impl FnOnce(&Stand)) -> (Stand, String) {
    let s = Stand::of(w);
    change(&s);
    let before = s.disk();
    let go = s.through(Only::Everything).await;
    let (state, why) = s.said(go.id, name);
    assert_eq!(state, "held", "{why}");
    assert_eq!((go.state.as_str(), go.titles["done"]), ("done", 4), "{:?}", s.titles(go.id));
    let ahead = s.go().ahead(s.list, Only::Everything).unwrap();
    assert_eq!((ahead.titles, ahead.held), (1, 1));
    // Nothing of the title was touched, and it is left alone as before.
    let after = s.disk();
    for (path, about) in before.iter().filter(|(path, _)| path.contains(name) || path.contains(&name.replace(' ', ".")))
    {
        assert_eq!(after.get(path), Some(about), "{path}: {:#?}", after.keys());
    }
    let id = s.titles(go.id).iter().find(|t| t.title.starts_with(name)).unwrap().title_id;
    assert_eq!(s.count(&format!("SELECT count(*) FROM hands_off_title WHERE title_id = {id}")), 1);
    assert_eq!(s.count(&format!("SELECT count(*) FROM request WHERE title_id = {id}")), 0);
    s.nothing_is_lost();
    assert!(!after.keys().any(|path| path.contains(".alphareign")), "{:#?}", after.keys());
    (s, why)
}

fn show(path: &str) -> String {
    format!("Shows/{path}")
}

#[tokio::test(flavor = "multi_thread")]
async fn what_changed_is_held_back() {
    let w = ready().await;
    let name = "Invented Show";
    let (mut s, why) = held(&w, name, |s| {
        std::fs::write(s.root.join(show(E1)), "another file of the old app").unwrap();
    })
    .await;
    assert!(why.contains("was changed since"), "{why}");
    // A new list shows it again, and its Go is for what is left.
    s.list = s.list_again().await;
    let go = s.through(Only::Everything).await;
    assert_eq!(go.titles, BTreeMap::from([("done".to_string(), 1)]));
    assert_eq!(s.count("SELECT count(*) FROM hands_off"), 0);

    let date = std::time::SystemTime::now();
    for (say, path) in [("was changed since", SUBTITLE), ("was changed since", E2)] {
        let (_, why) = held(&w, name, |s| {
            let file = std::fs::File::options().write(true).open(s.root.join(show(path))).unwrap();
            file.set_modified(date).unwrap();
        })
        .await;
        assert!(why.contains(say) && why.contains(path), "{why}");
    }
    let (_, why) = held(&w, name, |s| std::fs::remove_file(s.root.join(show(SEASON))).unwrap()).await;
    assert!(why.contains("season.nfo is not there any more"), "{why}");
    let (_, why) = held(&w, name, |s| small(&s.root.join("Shows/Invented Show/Season 01/new.mkv"))).await;
    assert!(why.contains("new.mkv is new"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_rules_stop_the_go() {
    let w = ready().await;
    for (sql, words) in [
        ("UPDATE library SET season_folders = 0 WHERE folder = 'Shows'", "The library"),
        ("UPDATE library SET retention = 'jit' WHERE folder = 'Shows'", "The library"),
        ("UPDATE quality_profile SET qualities = '[]' WHERE name = 'Any'", "The quality profile Any"),
        ("UPDATE file_rule SET enabled = 1 WHERE name = 'Much too short'", "The rule for files Much too short"),
    ] {
        let s = Stand::of(&w);
        let before = (s.disk(), s.rules());
        let go = s.press(Only::Everything).await;
        s.db().write().execute_batch(sql).unwrap();
        s.go().work().await.unwrap();
        let is = s.goes().get(go).unwrap();
        assert_eq!((is.state.as_str(), is.titles["left"]), ("stopped", 5), "{sql}");
        assert!(is.why.as_ref().unwrap().contains(words), "{is:?}");
        assert!((s.disk(), s.rules()) == before, "{sql}");
        // The same list cannot be begun again.
        let error = s.go().begin(s.sam, s.list, Only::Everything, &[]).await.unwrap_err();
        assert!(error.to_string().contains("Make the list again"), "{error}");
    }
    // Something new that changes nothing for these files stops nothing.
    let s = Stand::of(&w);
    s.db()
        .write()
        .execute_batch("INSERT INTO quality_profile (name, qualities, created_at) VALUES ('New', '[]', 1)")
        .unwrap();
    assert_eq!(s.through(Only::Everything).await.titles["done"], 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_written_over() {
    let w = ready().await;
    let taken = |path: &'static str| move |s: &Stand| small(&s.root.join(path));
    // A folder with the new name, that nobody knew of.
    let (s, why) = held(&w, "Invented Show", taken("Shows/Invented Show (2015)/mine.txt")).await;
    assert!(why.contains("Invented Show (2015) is taken"), "{why}");
    assert!(s.root.join("Shows/Invented Show (2015)/mine.txt").is_file());
    // The new name of a file.
    let film = "Films/Named Film (2010)/Named Film (2010) WEB-1080p.mkv";
    let (_, why) = held(&w, "Named Film", taken(film)).await;
    assert!(why.contains("is taken"), "{why}");
    // The film itself has its new name already when what lies beside it cannot get its own: all of it goes back.
    let beside = "Films/Named Film (2010)/Named Film (2010) WEB-1080p.nfo";
    let (s, _) = held(&w, "Named Film", taken(beside)).await;
    assert!(!s.root.join(film).exists());
    assert_eq!(std::fs::read_to_string(s.root.join(beside)).unwrap(), "This is Named Film (2010) WEB-1080p.nfo");
    // The same when it is copied to another disk.
    let (s, _) = held(&w, "Named Film", |s| {
        s.copies();
        taken(beside)(s);
    })
    .await;
    assert!(!s.root.join(film).exists());
}

/// The folder of a film gets another name, on the disk and in the database.
fn named(w: &World, film: &str, from: &str, to: &str) {
    let id = w.find(film).unwrap();
    std::fs::rename(w.root.join("Films").join(from), w.root.join("Films").join(to)).unwrap();
    w.db.write()
        .execute(
            "UPDATE media_file SET path = replace(path, ?1, ?2) WHERE item_id IN (SELECT id FROM item WHERE title_id = ?3)",
            ar_db::rusqlite::params![from, to, id],
        )
        .unwrap();
}

fn names_in(s: &Stand, folder: &str) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(s.root.join(folder))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("Film") || name.contains("film"))
        .collect();
    all.sort();
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn names_that_differ_in_letters_or_accents_lose_nothing() {
    let w = household().await;
    named(&w, "Made Up Film", "Made Up Film (2005)", "made up FILM (2005)");
    // The same accent written in two ways: as a letter of its own, and as a mark after the letter.
    named(&w, "Invented Film", "Invented Film (1999)", "Invente\u{301}d Film (1999)");
    let id = w.find("Invented Film").unwrap();
    w.db.write().execute("UPDATE title SET name = 'Invent\u{e9}d Film' WHERE id = ?1", [id]).unwrap();
    list_of(&w, &[]).await;
    let_go(&w);
    let s = Stand::of(&w);
    let (before, folders) = (s.disk(), s.folders());
    let go = s.through(Only::Everything).await;
    assert_eq!(go.titles["done"], 5, "{:?}", s.titles(go.id));
    let after = s.disk();
    assert_eq!(after.len(), before.len());
    let contents = |disk: &BTreeMap<String, About>| {
        let mut all: Vec<Vec<u8>> = disk.values().map(|about| about.0.clone()).collect();
        all.sort();
        all
    };
    assert_eq!(contents(&before), contents(&after));
    assert!(names_in(&s, "Films").contains(&"Made Up Film (2005)".to_string()), "{:?}", names_in(&s, "Films"));
    assert!(names_in(&s, "Films").contains(&"Invent\u{e9}d Film (1999)".to_string()), "{:?}", names_in(&s, "Films"));
    s.nothing_is_lost();
    s.undone(go.id).await;
    assert!(s.disk() == before, "{:#?}", s.disk().keys());
    assert_eq!(s.folders(), folders);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_titles_never_share_a_folder_by_the_go() {
    // Two films of one name and year, and two whose names differ only in their letters.
    for other in ["Invented Film", "INVENTED film"] {
        let w = household().await;
        let id = w.find("Made Up Film").unwrap();
        w.db.write()
            .execute("UPDATE title SET name = ?1, year = 1999 WHERE id = ?2", ar_db::rusqlite::params![other, id])
            .unwrap();
        let list = list_of(&w, &[]).await;
        let stays = Lists::new(w.db.clone()).files(list.id, id, None).unwrap();
        assert!(stays[0].what == "stays" && stays[0].why.contains("folder"), "{stays:?}");
        let_go(&w);
        let s = Stand::of(&w);
        let go = s.through(Only::Everything).await;
        assert_eq!(go.titles["done"], 5, "{:?}", s.titles(go.id));
        // It is taken over with the names it has.
        let known = s.known();
        assert!(known.contains(&format!("Films/{FILM2}")), "{known:?}");
        assert!(
            known.contains(&"Films/Invented Film (1999)/Invented Film (1999) Bluray-1080p.mkv".to_string()),
            "{known:?}"
        );
        s.nothing_is_lost();
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_without_rights_is_held_back() {
    use std::os::unix::fs::PermissionsExt;
    let w = ready().await;
    let set = |path: std::path::PathBuf, mode: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // The folder of the season: the folder of the show has its new name already when it is met.
    let (s, why) = held(&w, "Invented Show", |s| set(s.root.join("Shows/Invented Show/Season 01"), 0o555)).await;
    assert!(why.contains("no right"), "{why}");
    set(s.root.join("Shows/Invented Show/Season 01"), 0o755);
    // Once it has the rights, the same list does.
    let go = s.through(Only::Everything).await;
    assert_eq!(go.titles, BTreeMap::from([("done".to_string(), 1)]), "{:?}", s.titles(go.id));
    // One that cannot be read at all, which the list sees already.
    set(w.root.join("Shows/Invented Show/Extras"), 0o000);
    let list = list_of(&w, &[]).await;
    let show = w.find("Invented Show").unwrap();
    let lines = Lists::new(w.db.clone()).files(list.id, show, None).unwrap();
    assert!(lines.iter().any(|line| line.why.contains("cannot be read")), "{lines:?}");
    set(w.root.join("Shows/Invented Show/Extras"), 0o755);
    let s = Stand::of(&w);
    set(s.root.join("Shows/Invented Show/Extras"), 0o000);
    let go = s.through(Only::Title(show)).await;
    assert_eq!(go.titles, BTreeMap::from([("held".to_string(), 1)]));
    set(s.root.join("Shows/Invented Show/Extras"), 0o755);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_somebody_watches_waits() {
    let w = ready().await;
    let mut s = Stand::of(&w);
    let item = w.item("Invented Show", Some((1, 2)));
    let watched = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let now = watched.clone();
    s.services.lifecycle =
        s.services.lifecycle.clone().with_active_check(Arc::new(move |id| id == item && now.load(Ordering::SeqCst)));
    let before = s.disk();
    let go = s.through(Only::Everything).await;
    assert_eq!((go.state.as_str(), go.titles["waits"], go.titles["done"]), ("going", 1, 4));
    assert!(s.said(go.id, "Invented Show").1.contains("watching it"));
    for path in before.keys().filter(|path| path.starts_with("Shows")) {
        assert!(s.root.join(path).is_file(), "{path}");
    }
    // A few minutes later.
    watched.store(false, Ordering::SeqCst);
    s.go().work().await.unwrap();
    let go = s.goes().get(go.id).unwrap();
    assert_eq!((go.state.as_str(), go.titles["done"]), ("done", 5));
    // The same for taking it back.
    watched.store(true, Ordering::SeqCst);
    let undoing = s.undone(go.id).await;
    assert_eq!((undoing.titles["undone"], undoing.titles["undoing"]), (4, 1));
    watched.store(false, Ordering::SeqCst);
    s.go().work().await.unwrap();
    assert!(s.disk() == before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_somebody_watches_on_plex_or_jellyfin_waits() {
    let w = ready().await;
    let s = Stand::of(&w);
    let of = |title: &str| {
        let conn = w.db.read().unwrap();
        let sql = "SELECT f.path FROM media_file f JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
                    WHERE t.name = ?1 ORDER BY f.id LIMIT 1";
        conn.query_row(sql, [title], |r| r.get::<_, String>(0)).unwrap()
    };
    let (show, film) = (of("Invented Show"), of("Invented Film"));
    let before = s.disk();
    // Each server sees the files under a path of its own.
    w.fake.apps.lock().unwrap().watched = HashMap::from([
        ("plex", vec![format!("/data/Shows/{show}")]),
        ("jellyfin", vec![format!("D:\\Films\\{}", film.replace('/', "\\"))]),
    ]);
    let go = s.through(Only::Everything).await;
    assert_eq!((go.state.as_str(), go.titles["waits"], go.titles["done"]), ("going", 2, 3));
    assert!(s.said(go.id, "Invented Show").1.contains("watching it"));
    for path in before.keys().filter(|path| path.ends_with(&show) || path.ends_with(&film)) {
        assert!(s.root.join(path).is_file(), "{path}");
    }
    w.fake.apps.lock().unwrap().watched.clear();
    s.go().work().await.unwrap();
    assert_eq!(s.goes().get(go.id).unwrap().titles["done"], 5);
    assert!(w.fake.seen.lock().unwrap().iter().all(|request| request.starts_with("GET ")), "only read");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_says_what_goes_along_and_what_stays() {
    let w = ready().await;
    let list = Lists::new(w.db.clone()).all().unwrap().remove(0);
    let beside = |title: &str| -> BTreeMap<String, Option<String>> {
        let all = Lists::new(w.db.clone()).beside(list.id, w.find(title).unwrap()).unwrap();
        all.into_iter().map(|b| (b.path, b.becomes)).collect()
    };
    // The folder keeps its name: what has the name of the film goes with it, and the rest stays.
    assert_eq!(
        beside("Made Up Film"),
        BTreeMap::from([
            (POSTER.to_string(), Some("Made Up Film (2005)/Made Up Film (2005)-poster.jpg".to_string())),
            (FOLDER.to_string(), None),
        ])
    );
    // The whole folder goes.
    let show = beside("Invented Show");
    assert_eq!(show.len(), 3);
    assert!(show.values().all(|becomes| becomes.as_ref().is_some_and(|b| b.starts_with("Invented Show (2015)/"))));
    // What a system makes for itself is not named, and holds nothing back.
    let s = Stand::of(&w);
    std::fs::write(s.root.join("Shows/Invented Show/.DS_Store"), "x").unwrap();
    std::fs::create_dir(s.root.join("Films/Made Up Film (2005)/@eaDir")).unwrap();
    assert_eq!(s.through(Only::Everything).await.titles["done"], 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_gives_every_name_back() {
    let w = ready().await;
    let mut s = Stand::of(&w);
    let known =
        |rules: Vec<String>| -> Vec<String> { rules.into_iter().filter(|line| !line.starts_with("item")).collect() };
    let before = (s.disk(), s.folders(), known(s.rules()));
    let go = s.through(Only::Everything).await;
    // One title first, then the rest.
    let show = w.find("Invented Show").unwrap();
    s.goes().undo(go.id, Some(show)).unwrap();
    s.go().work().await.unwrap();
    assert!(s.root.join(format!("Shows/{E1}")).is_file() && !s.root.join(format!("Films/{FILM}")).exists());
    assert_eq!(s.count("SELECT count(*) FROM hands_off_title"), 1);
    assert_eq!(s.count(&format!("SELECT count(*) FROM request WHERE state = 'active' AND title_id = {show}")), 0);
    let all = s.undone(go.id).await;
    assert_eq!(all.titles, BTreeMap::from([("undone".to_string(), 5)]), "{:?}", s.titles(go.id));
    assert!(s.disk() == before.0, "{:#?}", s.disk().keys());
    assert_eq!((s.folders(), known(s.rules())), (before.1, before.2));
    // Nobody looks for anything.
    assert_eq!(s.count("SELECT count(*) FROM item WHERE state = 'wanted'"), 0);
    assert!(s.goes().undo(go.id, None).is_err(), "there is nothing more to undo");
    // And it can be carried out again, with a new list: the one from before says nothing of what came since.
    let list = s.list;
    let of_list = |title: i64| {
        let all = Lists::new(s.db().clone()).titles(list, None, 0, 500).unwrap();
        all.into_iter().find(|t| t.title_id == title).unwrap().now
    };
    assert_eq!(of_list(show), "undone");
    for only in [Only::Everything, Only::Title(show)] {
        assert_eq!(s.go().ahead(list, only).unwrap().titles, 0);
        let said = s.go().begin(s.sam, list, only, &[]).await.unwrap_err().to_string();
        assert!(said.contains("undone since this list was made") && said.contains("Make the list again"), "{said}");
    }
    s.list = s.list_again().await;
    assert_eq!(s.go().ahead(s.list, Only::Everything).unwrap().titles, 5);
    let go = s.through(Only::Everything).await;
    assert_eq!(go.titles["done"], 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_was_undone_waits_for_a_new_list_and_the_others_do_not() {
    let w = ready().await;
    let s = Stand::of(&w);
    let now = |name: &str| {
        let all = Lists::new(s.db().clone()).titles(s.list, None, 0, 500).unwrap();
        all.into_iter().find(|t| t.title.starts_with(name)).unwrap().now
    };
    assert_eq!(now("Invented Show"), "waits");
    let go = s.through(Only::Title(w.find("Invented Show").unwrap())).await;
    assert_eq!((now("Invented Show"), now("Invented Film")), ("over".into(), "waits".into()));
    s.undone(go.id).await;
    assert_eq!((now("Invented Show"), now("Invented Film")), ("undone".into(), "waits".into()));
    assert_eq!(s.go().ahead(s.list, Only::Everything).unwrap().titles, 4);
    assert_eq!(s.through(Only::Everything).await.titles, BTreeMap::from([("done".to_string(), 4)]));
    assert_eq!(s.count("SELECT count(*) FROM hands_off_title"), 1, "the one that was undone is left alone");
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_passes_over_what_is_not_there() {
    let w = ready().await;
    let s = Stand::of(&w);
    let go = s.through(Only::Everything).await;
    let (new, other) = {
        let conn = s.db().read().unwrap();
        let of = |path: &str| -> String {
            conn.query_row("SELECT becomes FROM takeover_list_entry WHERE path = ?1", [path], |r| r.get(0)).unwrap()
        };
        (s.root.join("Shows").join(of(E1)), s.root.join("Shows").join(of(E2)))
    };
    // One was replaced by a better one, and one is gone.
    std::fs::write(&new, "a better one").unwrap();
    std::fs::remove_file(&other).unwrap();
    // The old name of another title is taken.
    small(&s.root.join("Films").join(FILM));
    let go = s.undone(go.id).await;
    assert_eq!((go.titles["undone"], go.titles["done"]), (4, 1), "{:?}", s.titles(go.id));
    let (state, why) = s.said(go.id, "Invented Show");
    assert!(state == "undone" && why.contains("Passed over") && why.contains("and 1 more"), "{why}");
    // The folder is the old one, the better file is in it, and AlphaReign knows where.
    let better = s.root.join("Shows/Invented Show/Season 01").join(new.file_name().unwrap());
    assert_eq!(std::fs::read_to_string(better).unwrap(), "a better one");
    let (state, why) = s.said(go.id, "Invented Film");
    assert!(state == "done" && why.contains("could not be undone") && why.contains("is taken now"), "{why}");
    let film = w.find("Invented Film").unwrap();
    assert_eq!(s.count(&format!("SELECT count(*) FROM hands_off_title WHERE title_id = {film}")), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn hard_links_stay_linked() {
    use std::os::unix::fs::MetadataExt;
    let w = ready().await;
    for copies in [false, true] {
        let s = Stand::of(&w);
        if copies {
            s.copies();
        }
        // A torrent seeds the episode from its own folder.
        let (seeded, old) = (s.dir.join("seeded.mkv"), s.root.join(show(E1)));
        std::fs::hard_link(&old, &seeded).unwrap();
        let about = |path: &std::path::Path| {
            let meta = std::fs::metadata(path).unwrap();
            (meta.ino(), meta.modified().unwrap(), std::fs::read(path).unwrap())
        };
        let before = about(&seeded);
        let go = s.through(Only::Everything).await;
        assert_eq!(go.titles["done"], 5);
        assert_eq!(about(&seeded), before);
        let new = s.root.join(expected()[show(E1).as_str()]);
        assert_eq!(about(&new).0 == before.0, !copies, "a copy to another disk is a file of its own");
        assert_eq!((about(&new).1, about(&new).2), (before.1, before.2.clone()));
        s.undone(go.id).await;
        assert_eq!(about(&seeded), before);
        assert!(old.is_file());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_goes_after_the_go_unless_it_was_chosen() {
    let w = household().await;
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    // The library of the shows is just-in-time, and Sam has watched every episode, now and long ago.
    w.db.write()
        .execute_batch(&format!(
            "UPDATE library SET retention = 'jit' WHERE folder = 'Shows';
             INSERT OR REPLACE INTO watch_state (user_id, item_id, played_at)
                 SELECT {sam}, f.item_id, {SEEN} FROM media_file f;
             -- AlphaReign looked after the show before: Sam asked for it, and its files came with the import.
             DELETE FROM hands_off_title WHERE title_id = {show};
             INSERT INTO request (user_id, title_id, state, created_at) VALUES ({sam}, {show}, 'active', {ADDED});
             INSERT INTO request_item (request_id, item_id)
                 SELECT (SELECT max(id) FROM request), i.id FROM item i JOIN media_file f ON f.item_id = i.id WHERE i.title_id = {show};
             INSERT INTO hands_off_item (item_id, at)
                 SELECT i.id, {ADDED} FROM item i JOIN media_file f ON f.item_id = i.id WHERE i.title_id = {show};",
            sam = w.sam,
            show = w.find("Invented Show").unwrap()
        ))
        .unwrap();
    let library = w.count("SELECT id FROM library WHERE folder = 'Shows'");
    let key = format!("jit:{library}");
    list_of(&w, &[]).await;
    let theirs = {
        let_go(&w);
        Stand::of(&w)
    };
    assert_eq!(theirs.through(Only::Everything).await.titles["done"], 5);
    let all = theirs.disk();
    for _ in 0..2 {
        theirs.services.lifecycle.sweep().unwrap();
        theirs.services.lifecycle.make_room().unwrap();
        theirs.services.lifecycle.top_up_all(None).unwrap();
    }
    assert!(theirs.disk() == all, "nothing goes");

    // Chosen, with the number in front of them: just these go.
    let list = list_of(&w, &[(&key, Side::Ours)]).await;
    let rule = list.summary.unwrap().rules.into_iter().find(|rule| rule.key == key).unwrap();
    let ours = Stand::of(&w);
    // The number beside the button is that of the titles it is for, and none is left when they are through.
    let ahead = |only| ours.go().ahead(ours.list, only).unwrap();
    assert_eq!(ahead(Only::Everything).deleted as usize, rule.deletes.unwrap().0);
    assert_eq!((ahead(Only::Everything).titles, ahead(Only::Library(library)).titles), (5, 1));
    let films = ahead(Only::Library(w.count("SELECT id FROM library WHERE folder = 'Films'")));
    assert_eq!((films.deleted, films.deleted_when), (0, None));
    // It says when: with no delay soon, and not at once.
    let when = || ahead(Only::Everything).deleted_when.unwrap();
    assert!(
        when().starts_with("Not at once:")
            && when().ends_with("each goes a few minutes after its title is taken over.")
    );
    assert_eq!(ours.through(Only::Everything).await.titles["done"], 5);
    assert_eq!(ahead(Only::Everything), Default::default());
    let before = ours.disk();
    ours.services.lifecycle.sweep().unwrap();
    let after = ours.disk();
    let videos = |disk: &BTreeMap<String, About>| {
        disk.keys().filter(|path| path.starts_with("Shows") && path.ends_with("mkv")).count()
    };
    assert_eq!(rule.deletes.unwrap().0, videos(&before) - videos(&after));
    assert!(rule.deletes.unwrap().0 > 0);
    assert!(before.keys().filter(|path| path.starts_with("Films")).all(|path| after.contains_key(path)));
}

/// Each file of the list is where its lines say, also one that is deleted only later.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_deleted_later_is_where_the_list_says() {
    for all_seen in [true, false] {
        let w = household().await;
        w.settings.set("jit.delete_delay_hours", json!(72)).unwrap();
        let show = w.find("Invented Show").unwrap();
        w.db.write()
            .execute_batch(&format!(
                "UPDATE library SET retention = 'jit' WHERE folder = 'Shows';
                 DELETE FROM hands_off_title WHERE title_id = {show};
                 INSERT INTO request (user_id, title_id, state, created_at) VALUES ({sam}, {show}, 'active', {ADDED});
                 INSERT INTO request_item (request_id, item_id)
                     SELECT (SELECT max(id) FROM request), i.id FROM item i JOIN media_file f ON f.item_id = i.id WHERE i.title_id = {show};
                 INSERT INTO hands_off_item (item_id, at)
                     SELECT i.id, {ADDED} FROM item i JOIN media_file f ON f.item_id = i.id WHERE i.title_id = {show};
                 INSERT OR REPLACE INTO watch_state (user_id, item_id, played_at)
                     SELECT {sam}, i.id, {SEEN} FROM item i JOIN media_file f ON f.item_id = i.id
                      WHERE i.title_id = {show} AND ({all_seen} OR i.episode_number = 1);",
                sam = w.sam,
            ))
            .unwrap();
        let key = format!("jit:{}", w.count("SELECT id FROM library WHERE folder = 'Shows'"));
        let list = list_of(&w, &[(&key, Side::Ours)]).await;
        let lines = Lists::new(w.db.clone()).files(list.id, show, None).unwrap();
        let later: Vec<_> = lines.iter().filter(|line| line.what == "deleted").collect();
        assert!(!later.is_empty(), "{lines:?}");
        // All of it goes: the folder keeps its name. Some of it goes: that goes along until then, and the list says so.
        assert!(later.iter().all(|line| line.becomes.is_none() == all_seen), "{all_seen} {later:?}");
        assert_eq!(
            later.len()
                == lines.iter().filter_map(|line| line.path.as_ref()).collect::<std::collections::BTreeSet<_>>().len(),
            all_seen
        );
        let_go(&w);
        let s = Stand::of(&w);
        let when = || s.go().ahead(s.list, Only::Title(show)).unwrap().deleted_when.unwrap();
        assert!(when().ends_with("each goes 3 days after its title is taken over."), "{}", when());
        s.services.settings.set("jit.delete_delay_hours", json!(1)).unwrap();
        assert!(when().ends_with("each goes 1 hour after its title is taken over."), "{}", when());
        s.services.settings.set("jit.delete_delay_hours", json!(72)).unwrap();
        s.db().write().execute("UPDATE library SET by_season = 1", []).unwrap();
        assert!(when().ends_with("a file stays until the whole season was watched."), "{}", when());
        s.db().write().execute("UPDATE library SET by_season = 0", []).unwrap();
        assert_eq!(s.through(Only::Title(show)).await.titles["done"], 1);
        for line in &lines {
            let Some(path) = line.becomes.as_ref().or(line.path.as_ref()) else { continue };
            assert!(s.root.join("Shows").join(path).exists(), "{all_seen} {path} {lines:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_look_for_gone_files_waits_for_a_step() {
    let w = ready().await;
    let s = Stand::of(&w);
    let (old, new) = (s.root.join(show(E1)), s.root.join("Shows/Invented Show/Season 01/new name.mkv"));
    let lifecycle = s.services.lifecycle.clone();
    let names = s.services.lifecycle.hold_names();
    std::fs::rename(&old, &new).unwrap();
    let look = std::thread::spawn(move || lifecycle.forget_vanished_files().unwrap());
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!look.is_finished(), "it waits");
    s.db()
        .write()
        .execute("UPDATE media_file SET path = 'Invented Show/Season 01/new name.mkv' WHERE path = ?1", [E1])
        .unwrap();
    drop(names);
    assert_eq!(look.join().unwrap().gone, 0);
    assert_eq!(s.count("SELECT count(*) FROM media_file WHERE deleted_at IS NOT NULL"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_go_while_the_old_app_is_at_work() {
    let w = household().await;
    list_of(&w, &[]).await;
    let s = Stand::of(&w);
    let before = (s.disk(), s.rules());
    let refused = |only: Only, off: Vec<i64>| {
        let go = s.go();
        let (sam, list) = (s.sam, s.list);
        async move {
            match go.begin(sam, list, only, &off).await.unwrap() {
                Pressed::Refused { apps } => apps,
                Pressed::Begun { .. } => vec![],
            }
        }
    };
    let apps = refused(Only::Everything, vec![]).await;
    assert_eq!(
        apps.iter().map(|app| (app.name.as_str(), app.answers, app.titles)).collect::<Vec<_>>(),
        [("Radarr", true, 4), ("Sonarr", true, 1)]
    );
    assert!(apps[0].some.contains(&"Waiting Film".to_string()));
    // Saying that it is off does not help while it answers.
    assert_eq!(refused(Only::Everything, vec![w.radarr, w.sonarr]).await.len(), 2);
    // Only the titles of this Go count.
    let show = w.find("Invented Show").unwrap();
    assert_eq!(refused(Only::Title(show), vec![]).await.len(), 1);
    assert_eq!(s.count("SELECT count(*) FROM takeover_go"), 0);
    let_go(&w);
    w.fake.apps.lock().unwrap().down.insert("radarr");
    let apps = refused(Only::Everything, vec![]).await;
    assert_eq!(apps.iter().map(|app| (app.name.as_str(), app.answers)).collect::<Vec<_>>(), [("Radarr", false)]);
    assert!((s.disk(), s.rules()) == before);
    assert!(refused(Only::Everything, vec![w.radarr]).await.is_empty());

    // It is switched on again and looks after one, before the Go was at it: that stops it.
    w.fake.apps.lock().unwrap().down.clear();
    monitored(&w, 0);
    s.go().work().await.unwrap();
    let go = s.goes().all().unwrap().remove(0);
    assert!(go.state == "paused" && go.why.as_ref().unwrap().starts_with("Radarr looks after 1"), "{go:?}");
    assert!(s.disk() == before.0);
    assert!(matches!(s.go().resume(go.id, &[]).await.unwrap(), Pressed::Refused { .. }));
    let_go(&w);
    assert_eq!(s.go().resume(go.id, &[]).await.unwrap(), Pressed::Begun { id: go.id });
    s.go().work().await.unwrap();
    assert_eq!(s.goes().get(go.id).unwrap().titles["done"], 5);
    // Nothing was ever written to them.
    assert!(w.fake.seen.lock().unwrap().iter().all(|request| request.starts_with("GET ")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_go_says_which_app_it_waits_for() {
    let w = ready().await;
    let s = Stand::of(&w);
    let id = s.press(Only::Everything).await;
    let waits = || {
        let go = s.goes().get(id).unwrap();
        (
            go.state,
            go.waits_for_apps.iter().map(|app| (app.source_id, app.name.clone(), app.answers)).collect::<Vec<_>>(),
        )
    };
    assert_eq!(waits(), ("going".into(), vec![]));
    w.fake.apps.lock().unwrap().down.insert("radarr");
    s.go().work().await.unwrap();
    assert_eq!(waits(), ("going".into(), vec![(w.radarr, "Radarr".into(), false)]));
    assert_eq!(s.goes().get(id).unwrap().waits_for_apps[0].titles, 4);
    // Paused meanwhile it waits for a person, not for the app.
    s.goes().pause(id).unwrap();
    assert_eq!(waits(), ("paused".into(), vec![]));
    assert_eq!(s.go().resume(id, &[w.radarr]).await.unwrap(), Pressed::Begun { id });
    assert_eq!(waits(), ("going".into(), vec![]));
    s.go().work().await.unwrap();
    assert_eq!(waits(), ("done".into(), vec![]));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_press_twice_is_one_go() {
    let w = ready().await;
    let mut s = Stand::of(&w);
    let film = Only::Title(w.find("Invented Film").unwrap());
    let (one, two) = ("made-up-press-1", "made-up-press-2");
    let (sam, list) = (s.sam, s.list);
    let goes = |s: &Stand| s.count("SELECT count(*) FROM takeover_go");
    // Twice at the same moment, as when a connection breaks and the app asks again at once.
    let (a, b) = (s.go(), s.go());
    let (a, b) =
        tokio::join!(a.begin_once(Some(one), sam, list, film, &[]), b.begin_once(Some(one), sam, list, film, &[]));
    let first = a.unwrap();
    assert_eq!((b.unwrap(), goes(&s)), (first.clone(), 1));
    // And after the server started again, also when that Go is long over and another one could begin.
    s = start_again(s).await;
    let Pressed::Begun { id } = first else { panic!("{first:?}") };
    assert_eq!(s.goes().get(id).unwrap().state, "done");
    assert_eq!(s.go().begin_once(Some(one), sam, list, film, &[]).await.unwrap(), first);
    assert_eq!(goes(&s), 1);
    // The same id for something else is a mistake of the app, and begins nothing.
    let other = s.go().begin_once(Some(one), sam, list, Only::Everything, &[]).await;
    assert!(matches!(other, Err(TakeoverError::Invalid(why)) if why.contains("another press")));
    assert!(s.go().begin_once(Some("short"), sam, list, film, &[]).await.is_err());
    assert_eq!(goes(&s), 1);
    // Another press is another Go.
    let Pressed::Begun { id } = s.go().begin_once(Some(two), sam, list, Only::Everything, &[]).await.unwrap() else {
        panic!()
    };
    assert_eq!(goes(&s), 2);

    // Going on counts once too: a late second one does not take back a pause that came after it.
    let go_on = "made-up-press-3";
    s.goes().pause(id).unwrap();
    assert_eq!(s.go().resume_once(Some(go_on), id, &[]).await.unwrap(), Pressed::Begun { id });
    s.goes().pause(id).unwrap();
    assert_eq!(s.go().resume_once(Some(go_on), id, &[]).await.unwrap(), Pressed::Begun { id });
    assert_eq!(s.goes().get(id).unwrap().state, "paused");
    assert_eq!(s.go().resume_once(Some("made-up-press-4"), id, &[]).await.unwrap(), Pressed::Begun { id });
    assert_eq!(s.goes().get(id).unwrap().state, "going");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_press_that_was_refused_stays_refused() {
    let w = ready().await;
    let s = Stand::of(&w);
    w.fake.apps.lock().unwrap().down.insert("radarr");
    let press = async |id: &str, off: &[i64]| s.go().begin_once(Some(id), s.sam, s.list, Only::Everything, off).await;
    let refused = press("made-up-press-1", &[]).await.unwrap();
    assert!(matches!(&refused, Pressed::Refused { apps } if apps[0].source_id == w.radarr));
    w.fake.apps.lock().unwrap().down.clear();
    assert_eq!(press("made-up-press-1", &[]).await.unwrap(), refused);
    assert_eq!(s.count("SELECT count(*) FROM takeover_go"), 0);
    // A reason that is no answer is not kept: with a newer list the same id begins.
    let old = s.go().begin_once(Some("made-up-press-2"), s.sam, s.list - 1, Only::Everything, &[]).await;
    assert!(old.is_err());
    assert!(matches!(press("made-up-press-2", &[]).await.unwrap(), Pressed::Begun { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn marks_stay_while_plex_finds_the_files_again() {
    let w = household().await;
    w.db.write()
        .execute(
            "INSERT OR REPLACE INTO watch_state (user_id, item_id, played_at) SELECT ?1, item_id, unixepoch() FROM media_file",
            [w.sam],
        )
        .unwrap();
    list_of(&w, &[]).await;
    let_go(&w);
    let s = Stand::of(&w);
    let marks = "SELECT user_id || ' ' || item_id || ' ' || played_at FROM watch_state ORDER BY user_id, item_id";
    let before = s.rows(marks);
    assert!(!before.is_empty());
    s.through(Only::Everything).await;
    // Plex looks at its folders again: for a while it has none of the items, and then it has them as never watched.
    let servers = ar_mediaservers::MediaServers::new(s.db().clone(), s.services.lifecycle.clone());
    let had = std::mem::take(&mut w.fake.apps.lock().unwrap().plex);
    for _ in 0..3 {
        servers.sync_watched().await.unwrap();
        assert_eq!(s.rows(marks), before);
    }
    w.fake.apps.lock().unwrap().plex = had;
    let played = s.count("SELECT count(*) FROM watch_state WHERE played_at IS NOT NULL");
    assert_eq!(played as usize, before.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mark_is_not_taken_back_by_a_server_that_forgot_it_over_a_move() {
    let w = household().await;
    list_of(&w, &[]).await;
    let_go(&w);
    let s = Stand::of(&w);
    let go = s.through(Only::Everything).await;
    let servers = ar_mediaservers::MediaServers::new(s.db().clone(), s.services.lifecycle.clone());
    let marks = "SELECT user_id || ' ' || item_id FROM watch_state ORDER BY user_id, item_id";
    // Seen on Plex after the Go, and then it is undone. Plex has every file again, as never watched.
    let seen = |at: &str| {
        s.db()
            .write()
            .execute(
                &format!(
                    "INSERT OR REPLACE INTO watch_state (user_id, item_id, played_at, media_server_id)
                     SELECT ?1, item_id, {at}, ?2 FROM media_file WHERE deleted_at IS NULL"
                ),
                [w.sam, w.plex],
            )
            .unwrap();
        s.rows(marks)
    };
    let before = seen("unixepoch() - 60");
    assert!(!before.is_empty());
    s.undone(go.id).await;
    servers.sync_watched().await.unwrap();
    assert_eq!(s.rows(marks), before);
    // What was seen after the move can be taken off there, as ever.
    seen("unixepoch() + 60");
    let again = ar_mediaservers::MediaServers::new(s.db().clone(), s.services.lifecycle.clone());
    again.sync_watched().await.unwrap();
    assert!(s.rows(marks).len() < before.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_stop_and_going_on() {
    let w = ready().await;
    // Pressed while the third title is at work: that one is finished, and no more.
    for stop in [false, true] {
        let s = Stand::of(&w);
        let go = s.press(Only::Everything).await;
        let (goes, many) = (s.goes(), AtomicUsize::new(0));
        let hook = Arc::new(move |at: Point| {
            if at == Point::Noted && many.fetch_add(1, Ordering::SeqCst) == 2 {
                if stop {
                    goes.stop(go).unwrap()
                } else {
                    goes.pause(go).unwrap()
                };
            }
            false
        });
        s.go().with_hook(hook).work().await.unwrap();
        let is = s.goes().get(go).unwrap();
        if stop {
            assert_eq!((is.state.as_str(), is.titles["done"], is.titles["left"]), ("stopped", 3, 2));
            assert!(is.finished_at.is_some());
            // Nothing goes on by itself.
            let disk = s.disk();
            s.go().work().await.unwrap();
            assert!(s.disk() == disk);
            // The same list does for the rest.
            let more = s.through(Only::Everything).await;
            assert_eq!((more.state.as_str(), more.titles["done"]), ("done", 2));
        } else {
            assert_eq!((is.state.as_str(), is.titles["free"], is.titles["waits"]), ("paused", 3, 2));
            assert_eq!(s.count("SELECT count(*) FROM request"), 0);
            s.go().work().await.unwrap();
            assert_eq!(s.goes().get(go).unwrap().titles, is.titles);
            // A start of the server does not change that.
            s.go().recover().unwrap();
            s.go().work().await.unwrap();
            assert_eq!(s.goes().get(go).unwrap().titles, is.titles);
            s.go().resume(go, &[]).await.unwrap();
            s.go().work().await.unwrap();
            assert_eq!(s.goes().get(go).unwrap().titles["done"], 5);
        }
        s.nothing_is_lost();
        assert_eq!(s.count("SELECT count(*) FROM hands_off"), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_go_at_a_time() {
    let w = ready().await;
    let s = Stand::of(&w);
    let film = w.find("Invented Film").unwrap();
    let go = s.press(Only::Title(film)).await;
    assert_eq!(s.goes().get(go).unwrap().only_for.as_deref(), Some("Invented Film (1999)"));
    assert!(s.go().begin(s.sam, s.list, Only::Everything, &[]).await.is_err());
    // No list, and no import meanwhile.
    assert!(Lists::new(s.db().clone()).begin(s.sam, &Default::default()).is_err());
    assert!(ar_takeover::Runs::new(s.db().clone()).preview(s.sam, &w.everything()).is_err());
    s.go().work().await.unwrap();
    // Only that title.
    let changed: Vec<String> = s.disk().into_keys().filter(|path| path.contains("Bluray-1080p")).collect();
    assert_eq!(changed, ["Films/Invented Film (1999)/Invented Film (1999) Bluray-1080p.mkv"]);
    assert!(s.root.join(show(E1)).is_file() && s.root.join("Films").join(FILM2).is_file());
    assert_eq!(s.count("SELECT count(*) FROM hands_off_title"), 4);
    // Then a library.
    let library = s.count("SELECT id FROM library WHERE folder = 'Shows'");
    let go = s.through(Only::Library(library)).await;
    assert_eq!((go.only_for.as_deref(), go.titles["done"]), (Some("Shows"), 1));
    assert!(s.root.join("Films").join(FILM2).is_file());
    // And the list that was carried out stays, beside a newer one.
    s.list_again().await;
    s.list_again().await;
    assert_eq!(s.count(&format!("SELECT count(*) FROM takeover_list WHERE id = {}", s.list)), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_pauses_the_go() {
    let w = ready().await;
    let s = Stand::of(&w);
    s.copies();
    let before = s.disk();
    let id = s.press(Only::Everything).await;
    s.go().with_room(Arc::new(|_| Some(10))).work().await.unwrap();
    let go = s.goes().get(id).unwrap();
    assert!(go.state == "paused" && go.why.as_ref().unwrap().contains("too little room"), "{go:?}");
    assert!(s.disk() == before, "nothing was begun");
    s.go().resume(id, &[]).await.unwrap();
    s.go().work().await.unwrap();
    assert_eq!(s.goes().get(id).unwrap().titles["done"], 5);

    // The disk of the library is gone: every file would look deleted.
    let s = Stand::of(&w);
    let id = s.press(Only::Everything).await;
    std::fs::rename(s.root.join("Films"), s.dir.join("unplugged")).unwrap();
    std::fs::create_dir(s.root.join("Films")).unwrap();
    s.go().work().await.unwrap();
    let go = s.goes().get(id).unwrap();
    assert!(go.state == "paused" && go.why.as_ref().unwrap().contains("Is its disk connected"), "{go:?}");
    assert_eq!(go.titles["waits"], 5);
    std::fs::remove_dir(s.root.join("Films")).unwrap();
    std::fs::rename(s.dir.join("unplugged"), s.root.join("Films")).unwrap();
    s.go().resume(id, &[]).await.unwrap();
    s.go().work().await.unwrap();
    assert_eq!(s.goes().get(id).unwrap().titles["done"], 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_there_before_is_not_touched() {
    let w = world().await;
    for path in [FILM, FILM2] {
        small(&w.root.join("Films").join(path));
    }
    for path in [E1, E2] {
        small(&w.root.join("Shows").join(path));
    }
    // A library of AlphaReign's own, with a film under a name of its own, its request and its rules; and in the library
    // of the shows a show that AlphaReign looks after already.
    let profile = w.catalog.quality_profiles().unwrap()[1].id;
    let own = w.catalog.create_library("My films", "movie", "jit", profile).unwrap();
    let shows = w.catalog.create_library("Shows", "series", "keep", profile).unwrap();
    let folder = |library: &ar_catalog::Library| w.catalog.library_path(library);
    small(&folder(&own).join("odd name/odd.mkv"));
    small(&folder(&shows).join("long show/long.s01e01.mkv"));
    w.db.write()
        .execute_batch(&format!(
            "INSERT INTO title (id, kind, name, sort_name, year, library_id, added_at) VALUES
                 (900, 'movie', 'Odd Film', 'odd film', 2001, {}, 1), (901, 'series', 'Long Show', 'long show', 2015, {}, 1);
             INSERT INTO item (id, title_id, kind, season_number, episode_number, state, state_changed_at) VALUES
                 (900, 900, 'movie', NULL, NULL, 'on_disk', 1), (901, 901, 'episode', 1, 1, 'on_disk', 1);
             INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES
                 (900, {}, 'odd name/odd.mkv', 15, 1), (901, {}, 'long show/long.s01e01.mkv', 23, 1);
             INSERT INTO request (id, user_id, title_id, state, created_at) VALUES (900, {}, 900, 'active', 1);
             INSERT INTO request_item (request_id, item_id) VALUES (900, 900);",
            own.id, shows.id, own.id, shows.id, w.kim
        ))
        .unwrap();
    w.import().await;
    list_of(&w, &[]).await;
    let_go(&w);
    let s = Stand::of(&w);
    let of_ours = |lines: Vec<String>| -> Vec<String> {
        let ours = |line: &String| ["odd", "long show", " 900 ", " 901 "].iter().any(|what| line.contains(what));
        lines.into_iter().filter(ours).collect()
    };
    let disk = |s: &Stand| -> Vec<(String, About)> {
        s.disk().into_iter().filter(|(path, _)| path.contains("odd") || path.contains("long")).collect()
    };
    let libraries =
        "SELECT json_array(name, retention, quality_profile_id, is_default, preferences) FROM library ORDER BY id";
    let before = (of_ours(s.rules()), disk(&s), s.rows(libraries));
    assert!(before.0.len() >= 7 && before.1.len() == 2, "{before:?}");
    let go = s.through(Only::Everything).await;
    assert_eq!(go.titles["done"], 4, "{:?}", s.titles(go.id));
    assert!((of_ours(s.rules()), disk(&s), s.rows(libraries)) == before, "{:#?}", of_ours(s.rules()));
    s.undone(go.id).await;
    assert!((of_ours(s.rules()), disk(&s), s.rows(libraries)) == before);
}

/// Of a title that AlphaReign looked after before, only the file that came with the import is the matter of the Go.
#[tokio::test(flavor = "multi_thread")]
async fn a_title_of_alphareign_gets_only_the_names_of_what_came() {
    let w = household().await;
    let id = w.find("Invented Show").unwrap();
    let item = w.item("Invented Show", Some((1, 1)));
    w.db.write()
        .execute_batch(&format!(
            "DELETE FROM hands_off_title WHERE title_id = {id};
             INSERT INTO hands_off_item (item_id, at) VALUES ({item}, 1);"
        ))
        .unwrap();
    list_of(&w, &[]).await;
    let_go(&w);
    let s = Stand::of(&w);
    let before = s.disk();
    let go = s.through(Only::Title(id)).await;
    assert_eq!(go.titles["done"], 1, "{:?}", s.titles(go.id));
    let after = s.disk();
    let gone: Vec<&String> = before.keys().filter(|path| !after.contains_key(*path)).collect();
    assert_eq!(gone, [&show(SUBTITLE), &show(E1)]);
    assert!(after.contains_key(expected()[show(E1).as_str()]));
    s.nothing_is_lost();
    s.undone(go.id).await;
    assert!(s.disk() == before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_can_be_undone_while_the_others_move() {
    let w = ready().await;
    // In the moment when the third title is moved, and again when the first is asked for.
    for (point, nth) in [(Point::Moved, 3), (Point::Asked, 1)] {
        let s = Stand::of(&w);
        let before = s.disk();
        let go = s.press(Only::Everything).await;
        let first = s.titles(go)[0].title_id;
        let (goes, many) = (s.goes(), AtomicUsize::new(0));
        let hook = Arc::new(move |at: Point| {
            if at == point && many.fetch_add(1, Ordering::SeqCst) + 1 == nth {
                goes.undo(go, Some(first)).unwrap();
            }
            false
        });
        let server = s.go().with_hook(hook);
        server.work().await.unwrap();
        // At the last moment it is for the next look.
        server.work().await.unwrap();
        let is = s.goes().get(go).unwrap();
        assert_eq!((is.titles.get("undone"), is.titles.get("done")), (Some(&1), Some(&4)), "{point:?}: {is:?}");
        assert_eq!(s.count(&format!("SELECT count(*) FROM hands_off_title WHERE title_id = {first}")), 1);
        assert_eq!(s.count(&format!("SELECT count(*) FROM request WHERE title_id = {first} AND state = 'active'")), 0);
        let after = s.disk();
        let same = before.iter().filter(|(path, about)| after.get(*path) == Some(about)).count();
        assert!(same >= 1, "its files have their old names");
        s.nothing_is_lost();
    }
}

/// A request and what it asks for are written down one after the other.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_was_cut_short_is_made_whole() {
    let w = ready().await;
    let whole = Stand::of(&w);
    whole.through(Only::Everything).await;
    let asked = whole.count("SELECT count(*) FROM request");
    assert!(asked > 1);
    for nth in 1..=5 {
        let s = Stand::of(&w);
        s.press(Only::Everything).await;
        assert!(broken_at(&s, Point::Asked, nth).await);
        s.db()
            .write()
            .execute("DELETE FROM request_item WHERE request_id = (SELECT max(id) FROM request)", [])
            .unwrap();
        let s = start_again(s).await;
        s.go().work().await.unwrap();
        assert_eq!(s.rules(), whole.rules(), "{nth}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_jobs_at_once_are_one() {
    let w = ready().await;
    let s = Stand::of(&w);
    let id = s.press(Only::Everything).await;
    let server = s.go().with_hook(Arc::new(|_| {
        std::thread::sleep(std::time::Duration::from_millis(5));
        false
    }));
    let (one, two) = tokio::join!(server.work(), async {
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        server.work().await
    });
    assert!(one.is_ok() && two.unwrap().contains("at work already"));
    assert_eq!(s.goes().get(id).unwrap().titles["done"], 5);
}
