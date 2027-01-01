//! The Go (docs/takeover.md, part 3): a test for each rule, and a break at each point.

mod stand;
mod world;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ar_takeover::TakeoverError;
use ar_takeover::go::{Only, Point};
use ar_takeover::list::{ListMaker, Lists, Side};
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

/// Make the list once more, on a copy.
async fn listed_again(s: &Stand) -> i64 {
    let lists = Lists::new(s.db().clone());
    let begun = lists.begin(s.sam, &Default::default()).unwrap();
    let list = ListMaker::new(s.db().clone(), &s.dir, &s.root).work(begun.id).await.unwrap();
    assert_eq!(list.state, "ready", "{:?}", list.error);
    list.id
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
    s.list = listed_again(&s).await;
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
    let s = Stand::of(&w);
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
    // And it can be carried out again.
    assert_eq!(s.through(Only::Everything).await.titles["done"], 5);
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
