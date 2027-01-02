//! Old folders whose files go into a library that is here (docs/takeover.md): a test for each rule, and the kills.

mod stand;
mod world;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ar_catalog::LibraryOptions;
use ar_db::rusqlite::params;
use ar_takeover::go::Only;
use ar_takeover::into::{Into, OldFolder, Way};
use ar_takeover::list::{Choices, List, ListFile, ListMaker, Lists, Side};
use stand::*;
use world::*;

/// The libraries of this house, with one title that came in as a list long ago, and the old folders imported.
struct House {
    w: World,
    movies: i64,
    shows: i64,
    old_films: i64,
    old_shows: i64,
}

async fn house() -> House {
    let w = not_imported().await;
    let movies = w.catalog.create_library("Movies", "movie", "keep", 1).unwrap().id;
    w.catalog.create_library("Kids Movies", "movie", "keep", 1).unwrap();
    let shows = w.catalog.create_library("TV Shows", "series", "keep", 1).unwrap().id;
    w.catalog.add_movie(101, movies).await.unwrap();
    w.import().await;
    let old_films = w.title("Invented Film").library_id.unwrap();
    let old_shows = w.title("Invented Show").library_id.unwrap();
    assert!(old_films != movies && old_shows != shows);
    House { w, movies, shows, old_films, old_shows }
}

/// Every file is copied: as if each library were on a disk of its own, with so much room.
struct Disks(Way, Option<u64>);

const ONE: Disks = Disks(Way::Renamed, None);

async fn list(w: &World, choices: &[(&str, Side)], into: &[(i64, Option<i64>)], disks: Disks) -> List {
    let choices: Choices = choices.iter().map(|(key, side)| (key.to_string(), *side)).collect();
    let begun = Lists::new(w.db.clone()).begin_into(w.sam, &choices, &into.iter().copied().collect::<Into>()).unwrap();
    let Disks(way, room) = disks;
    let maker = ListMaker::new(w.db.clone(), w.db.path().parent().unwrap(), &w.root)
        .with_disks(Arc::new(move |_, _| way.clone()), Arc::new(move |_| room));
    let list = maker.work(begun.id).await.unwrap();
    let_go(w);
    list
}

/// Every line of a list, with the library of its title and the one it goes into.
struct Shown {
    library: String,
    into: Option<String>,
    line: ListFile,
}

impl std::ops::Deref for Shown {
    type Target = ListFile;
    fn deref(&self) -> &ListFile {
        &self.line
    }
}

fn lines(w: &World, list: i64) -> Vec<Shown> {
    let lists = Lists::new(w.db.clone());
    let of = |title: ar_takeover::list::ListTitle| {
        let files = lists.files(list, title.title_id, None).unwrap();
        let (library, into) = (title.library, title.into);
        files.into_iter().map(move |line| Shown { library: library.clone(), into: into.clone(), line })
    };
    lists.titles(list, None, 0, 500).unwrap().into_iter().flat_map(of).collect()
}

fn folder(list: &List, id: i64) -> OldFolder {
    assert_eq!(list.state, "ready", "{:?}", list.error);
    list.summary.as_ref().unwrap().folders.iter().find(|folder| folder.library_id == id).unwrap().clone()
}

/// Where each file is after the Go: as if it had been renamed in its library, and that had another name.
fn expected(s: &BTreeMap<String, About>) -> BTreeMap<&str, String> {
    let names = [
        (FILM, "Movies/Invented Film (1999)/Invented Film (1999) Bluray-1080p.mkv"),
        (FILM2, "Movies/Made Up Film (2005)/Made Up Film (2005).mkv"),
        (POSTER, "Movies/Made Up Film (2005)/Made Up Film (2005)-poster.jpg"),
        (FOLDER, "Movies/Made Up Film (2005)/folder.jpg"),
        (LOOSE, "Movies/Named Film (2010)/Named Film (2010) WEB-1080p.mkv"),
        (LOOSE_NFO, "Movies/Named Film (2010)/Named Film (2010) WEB-1080p.nfo"),
        (E1, "TV Shows/Invented Show (2015)/Season 01/Invented Show (2015) - S01E01 - Part 1 WEB-720p.mkv"),
        (SUBTITLE, "TV Shows/Invented Show (2015)/Season 01/Invented Show (2015) - S01E01 - Part 1 WEB-720p.en.srt"),
        (E2, "TV Shows/Invented Show (2015)/Season 01/Invented Show (2015) - S01E02 - Part 2 WEB-720p.mkv"),
        (SEASON, "TV Shows/Invented Show (2015)/Season 01/season.nfo"),
        (DOUBLE, "TV Shows/Invented Show (2015)/Season 02/Invented Show (2015) - S02E01-E02 WEB-720p.mkv"),
        (EXTRA, "TV Shows/Invented Show (2015)/Extras/Making Of.mkv"),
    ];
    let of = |path: &str| names.iter().find(|(old, _)| path.ends_with(old)).map(|(_, new)| new.to_string());
    s.keys().map(|path| (path.as_str(), of(path).unwrap_or_else(|| path.clone()))).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_folder_goes_into_the_library_of_its_kind_and_name() {
    let h = house().await;
    for disks in [ONE, Disks(Way::Copied, None)] {
        let copied = disks.0 == Way::Copied;
        let made = list(&h.w, &[], &[], disks).await;
        let films = folder(&made, h.old_films);
        assert_eq!((films.into, films.suggested), (Some(h.movies), Some(h.movies)));
        assert_eq!(films.choices.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Kids Movies", "Movies"]);
        assert_eq!((films.titles, films.files.files, films.stay), (4, 3, 0));
        assert_eq!(films.how.as_deref(), Some(if copied { "copied" } else { "renamed" }));
        assert_eq!(folder(&made, h.old_shows).into, Some(h.shows));
        let summary = made.summary.as_ref().unwrap();
        // Nine small files and what lies beside them; nothing is copied on one disk.
        assert_eq!(summary.copies.iter().map(|c| c.files).sum::<usize>(), if copied { 12 } else { 0 });
        assert!(summary.copies.iter().all(|c| c.fits));
        // Each line says where the file is, and where it goes.
        let lines = lines(&h.w, made.id);
        let line = lines.iter().find(|line| line.path.as_deref() == Some(FILM) && line.rule == "into").unwrap();
        assert_eq!(
            (line.what.as_str(), line.library.as_str(), line.into.as_deref()),
            ("moved", "Films", Some("Movies"))
        );
        assert!(line.why.contains("goes into the library Movies"), "{}", line.why);
        assert_eq!(line.becomes.as_deref(), Some("Invented Film (1999)/Invented Film (1999) Bluray-1080p.mkv"));
        assert!(!lines.iter().any(|line| matches!(line.what.as_str(), "deleted" | "renamed")));

        // Nothing has happened so far.
        let s = Stand::of(&h.w);
        let (old, folders, rules) = (s.disk(), s.folders(), s.rules());
        let go = s.through(Only::Everything).await;
        assert_eq!((go.state.as_str(), go.titles["done"]), ("done", go.titles.values().sum()), "{:?}", s.titles(go.id));
        let new = s.disk();
        assert_eq!(new.len(), old.len());
        for (path, becomes) in expected(&old) {
            assert_eq!(new.get(&becomes), Some(&old[path]), "{path} -> {becomes}: {:#?}", new.keys());
        }
        s.nothing_is_lost();
        for (name, library) in [("Invented Film", h.movies), ("Invented Show", h.shows)] {
            let id = h.w.title(name).id;
            assert_eq!(s.count(&format!("SELECT library_id FROM title WHERE id = {id}")), library);
        }
        // Their libraries were made for the old folders, and are empty now.
        assert!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows')").is_empty());
        assert!(!s.root.join("Films").exists() && !s.root.join("Shows").exists());

        let undone = s.undone(go.id).await;
        assert_eq!(undone.titles.keys().collect::<Vec<_>>(), ["undone"], "{:?}", s.titles(go.id));
        assert_eq!((s.disk(), s.rules()), (old, rules));
        let empty = |all: Vec<String>| all.into_iter().filter(|f| !f.contains("downloads")).collect::<Vec<_>>();
        assert_eq!(empty(s.folders()), empty(folders));
        assert_eq!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows') ORDER BY 1"), ["Films", "Shows"]);
        assert_eq!(s.count("SELECT count(*) FROM hands_off_library WHERE made = 1"), 2);
        // And it can be listed and carried out again.
        let mut s = s;
        s.list = s.list_again().await;
        assert_eq!(s.through(Only::Everything).await.titles["done"], go.titles["done"]);
        assert_eq!(s.disk().keys().collect::<Vec<_>>(), new.keys().collect::<Vec<_>>());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_point_survives_a_kill_on_the_way_to_another_library() {
    let h = house().await;
    let mut tried = BTreeMap::new();
    for way in [Way::Renamed, Way::Copied] {
        list(&h.w, &[], &[], Disks(way, None)).await;
        survives(|| Stand::of(&h.w), &mut tried).await;
    }
    assert_eq!(tried.len(), POINTS.len(), "{tried:?}");
    println!("{tried:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_folder_can_stay_a_library_of_its_own() {
    let h = house().await;
    let made = list(&h.w, &[], &[(h.old_films, None)], ONE).await;
    let films = folder(&made, h.old_films);
    assert_eq!((films.into, films.suggested, films.how), (None, Some(h.movies), None));
    // A choice about a library that is not there any more says nothing.
    let made = list(&h.w, &[], &[(h.old_films, None), (98, Some(99)), (h.old_shows, Some(99))], ONE).await;
    assert_eq!((folder(&made, h.old_films).into, folder(&made, h.old_shows).into), (None, Some(h.shows)));
    let s = Stand::of(&h.w);
    s.through(Only::Everything).await;
    assert!(s.disk().contains_key("Films/Invented Film (1999)/Invented Film (1999) Bluray-1080p.mkv"));
    assert_eq!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows')"), ["Films"]);
    s.nothing_is_lost();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_library_of_the_same_kind_can_be_chosen() {
    let h = house().await;
    for (from, to, says) in [
        (h.old_films, h.shows, "cannot go into that library"),
        (h.old_films, h.old_shows, "cannot go into that library"),
        (h.movies, h.old_films, "made no library"),
    ] {
        let made = list(&h.w, &[], &[(from, Some(to))], ONE).await;
        let error = made.error.unwrap_or_default();
        assert!(made.state == "failed" && error.contains(says), "{} {error}", made.state);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rules_of_the_new_library_count_and_nothing_is_deleted_by_them_unasked() {
    let h = house().await;
    h.w.db.write().execute("UPDATE library SET retention = 'jit' WHERE id = ?1", [h.movies]).unwrap();
    h.w.settings.set("jit.enabled", true.into()).unwrap();
    // Sam asked for it, and watched it long ago.
    let film = h.w.title("Invented Film").id;
    let item = h.w.item("Invented Film", None);
    {
        let conn = h.w.db.write();
        conn.execute(
            "INSERT INTO request (user_id, title_id, state, created_at) VALUES (?1, ?2, 'active', 1)",
            params![h.w.sam, film],
        )
        .unwrap();
        conn.execute("INSERT INTO request_item (request_id, item_id) VALUES (last_insert_rowid(), ?1)", [item])
            .unwrap();
    }
    h.w.db
        .write()
        .execute(
            "INSERT OR REPLACE INTO watch_state (user_id, item_id, played_at) VALUES (?1, ?2, ?3)",
            [h.w.sam, item, SEEN],
        )
        .unwrap();
    let key = format!("jit:{}", h.movies);
    let made = list(&h.w, &[], &[], ONE).await;
    let summary = made.summary.unwrap();
    let rule = summary.rules.iter().find(|rule| rule.key == key).unwrap_or_else(|| panic!("{:#?}", summary.rules));
    assert_eq!((rule.name.as_str(), rule.chosen), ("Movies", Some(Side::Theirs)));
    assert_eq!(rule.deletes.map(|(files, _)| files), Some(1), "{rule:?}");
    assert_eq!(summary.rules.iter().filter(|rule| rule.key.starts_with("jit:")).count(), 1);
    assert!(!lines(&h.w, made.id).iter().any(|line| line.what == "deleted"));

    // Chosen, the list names it, and says where it is until then.
    let made = list(&h.w, &[(&key, Side::Ours)], &[], ONE).await;
    let lines = lines(&h.w, made.id);
    let gone: Vec<_> = lines.iter().filter(|line| line.what == "deleted").collect();
    assert_eq!(gone.len(), 1);
    assert!(gone[0].path.as_deref() == Some(FILM) && gone[0].why.contains("Until then it is in the library Movies"));
    assert_eq!(gone[0].library, "Films");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_whose_place_is_taken_stays_where_it_is() {
    let h = house().await;
    // Something nobody knows has the name already.
    small(&h.w.root.join("Movies/Made Up Film (2005)/Made Up Film (2005).mkv"));
    let made = list(&h.w, &[], &[], ONE).await;
    // The folder is there, and the file gets the name it had instead.
    assert_eq!(folder(&made, h.old_films).stay, 0);
    small(&h.w.root.join("Movies/Made Up Film (2005)/made.up.film.mkv"));
    let made = list(&h.w, &[], &[], ONE).await;
    assert_eq!(folder(&made, h.old_films).stay, 1);
    let lines = lines(&h.w, made.id);
    let line = lines.iter().find(|line| line.path.as_deref() == Some(FILM2)).unwrap();
    assert_eq!((line.what.as_str(), line.rule.as_str()), ("stays", "into"));
    assert!(line.why.contains("It stays in the library Films") && line.why.contains("nothing is written over"));
    let s = Stand::of(&h.w);
    let old = s.disk();
    let go = s.through(Only::Everything).await;
    assert_eq!(go.titles["done"], go.titles.values().sum::<i64>());
    let new = s.disk();
    for path in [FILM2, POSTER, FOLDER].map(|path| format!("Films/{path}")) {
        assert_eq!(new.get(&path), old.get(&path), "{path}");
    }
    assert_eq!(new.len(), old.len());
    // So its library is not empty, and stays.
    assert_eq!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows')"), ["Films"]);
    s.nothing_is_lost();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_with_anything_in_it_stays() {
    let h = house().await;
    small(&h.w.root.join("Films/Holiday/beach.jpg"));
    std::fs::create_dir_all(h.w.root.join("Shows/nothing in here")).unwrap();
    list(&h.w, &[], &[], ONE).await;
    let s = Stand::of(&h.w);
    s.through(Only::Everything).await;
    assert!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows')").is_empty());
    assert!(s.root.join("Films/Holiday/beach.jpg").is_file());
    assert!(s.root.join("Shows/nothing in here").is_dir());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_done_is_refused_before_anything_begins() {
    let h = house().await;
    let why = "AlphaReign cannot write in the folder /somewhere.".to_string();
    let made = list(&h.w, &[], &[], Disks(Way::Refused(why.clone()), None)).await;
    let films = folder(&made, h.old_films);
    assert_eq!((films.how.as_deref(), films.why), (Some("refused"), Some(why.clone())));
    let s = Stand::of(&h.w);
    let old = s.disk();
    let error = s.go().begin(s.sam, s.list, Only::Everything, &[]).await.unwrap_err().to_string();
    assert!(error.contains(&why) && error.contains("Films"), "{error}");

    // So many bytes are free, and the files have more.
    let made = list(&h.w, &[], &[], Disks(Way::Copied, Some(100))).await;
    let copies = &made.summary.unwrap().copies;
    assert!(copies.iter().any(|copies| !copies.fits && copies.free.is_some()), "{copies:?}");
    let s = Stand::of(&h.w);
    // The copies go to another disk here, so each needs its own room.
    let room = Arc::new(|_: &std::path::Path| Some(1));
    let error = s.go().with_room(room).begin(s.sam, s.list, Only::Everything, &[]).await.unwrap_err().to_string();
    assert!(error.contains("too little room") && error.contains("Nothing was begun"), "{error}");
    assert_eq!((s.disk(), s.goes().all().unwrap().len()), (old, 0));
    // With room it goes.
    assert_eq!(s.through(Only::Everything).await.state, "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_library_goes_and_the_list_holds_for_the_others() {
    let h = house().await;
    list(&h.w, &[], &[], ONE).await;
    let s = Stand::of(&h.w);
    let first = s.through(Only::Library(h.old_films)).await;
    assert_eq!(first.only_for.as_deref(), Some("Films"));
    assert_eq!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows')"), ["Shows"]);
    s.through(Only::Library(h.old_shows)).await;
    assert!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows')").is_empty());
    // One title comes back, and its library with it. The others stay where they are now.
    let film = h.w.title("Made Up Film").id;
    s.goes().undo(first.id, Some(film)).unwrap();
    s.go().work().await.unwrap();
    assert_eq!(s.rows("SELECT name FROM library WHERE name IN ('Films', 'Shows')"), ["Films"]);
    let of = |path: &str| s.disk().contains_key(path);
    assert!(of(&format!("Films/{FILM2}")));
    assert!(of("Movies/Invented Film (1999)/Invented Film (1999) Bluray-1080p.mkv"));
    s.nothing_is_lost();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_comes_back_when_its_name_or_its_number_is_taken() {
    let h = house().await;
    list(&h.w, &[], &[], ONE).await;
    let s = Stand::of(&h.w);
    let old = s.disk();
    let go = s.through(Only::Everything).await;
    let new: Vec<i64> = ["Films", "Shows"]
        .iter()
        .map(|name| {
            let options = LibraryOptions { folder: Some(format!("other-{name}")), ..Default::default() };
            s.services.catalog.create_library_with(name, "movie", "keep", 1, &options).unwrap().id
        })
        .collect();
    assert!(new.contains(&h.old_films) || new.contains(&h.old_shows), "the numbers are given again: {new:?}");
    s.undone(go.id).await;
    assert_eq!(s.disk(), old);
    assert_eq!(
        s.rows("SELECT name FROM library WHERE folder IN ('Films', 'Shows') ORDER BY 1"),
        ["Films 2", "Shows 2"]
    );
    let folders: BTreeSet<String> =
        s.rows("SELECT DISTINCT l.folder FROM title t JOIN library l ON l.id = t.library_id").into_iter().collect();
    assert_eq!(folders, BTreeSet::from(["Films".to_string(), "Shows".to_string()]));
    s.nothing_is_lost();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_media_servers_look_at_both_libraries() {
    let h = house().await;
    {
        let conn = h.w.db.write();
        conn.execute("DELETE FROM library_link", []).unwrap();
        for (library, key) in [(h.old_films, "4"), (h.old_shows, "5"), (h.shows, "6")] {
            conn.execute(
                "INSERT INTO library_link (media_server_id, library_id, server_key)
                 SELECT min(id), ?1, ?2 FROM media_server",
                params![library, key],
            )
            .unwrap();
        }
    }
    if h.w.count("SELECT count(*) FROM library_link") == 0 {
        panic!("this house has no media server");
    }
    list(&h.w, &[], &[], ONE).await;
    let s = Stand::of(&h.w);
    let links = "SELECT library_id || ' ' || server_key FROM library_link ORDER BY library_id, server_key";
    let before = s.rows(links);
    let go = s.through(Only::Everything).await;
    // The new library had none, and is shown by the old section now. The other one keeps its own.
    assert_eq!(s.rows(links), [format!("{} 4", h.movies), format!("{} 6", h.shows)]);
    let asked = s.rows("SELECT payload FROM job WHERE kind = 'library_changed' AND state = 'queued' ORDER BY id");
    assert!(asked.iter().any(|payload| payload.contains("\"serverKey\":\"5\"")), "{asked:?}");
    assert!(asked.iter().any(|payload| payload.contains(&format!("\"libraryId\":{}", h.movies))), "{asked:?}");
    s.undone(go.id).await;
    assert_eq!(s.rows(links), before);
}
