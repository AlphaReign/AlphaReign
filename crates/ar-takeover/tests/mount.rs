//! The media folder is mounted one folder higher (docs/takeover.md, "One mount above both folders"): a test for each
//! rule, and a made-up house in which everything of it comes together.

mod stand;
mod world;

use std::collections::BTreeMap;
use std::path::PathBuf;

use ar_catalog::LibraryOptions;
use ar_db::media;
use ar_db::rusqlite::params;
use ar_takeover::go::Only;
use ar_takeover::list::Lists;
use ar_takeover::mount::{Followed, follow, follow_torrents};
use serde_json::json;
use stand::*;
use world::*;

/// The household, and its media folder in another one, beside a folder AlphaReign has nothing to do with.
async fn higher() -> (World, PathBuf) {
    let w = household().await;
    let parent = w.root.with_file_name("disk");
    std::fs::create_dir_all(&parent).unwrap();
    std::fs::rename(&w.root, parent.join("house")).unwrap();
    small(&parent.join("old/movies/Another (2001)/another.mkv"));
    (w, parent)
}

fn rows(w: &World, sql: &str) -> Vec<String> {
    let conn = w.db.read().unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
}

/// Everything that says where something is.
fn places(w: &World) -> Vec<String> {
    let mut all = rows(w, "SELECT id || ' ' || folder FROM library ORDER BY id");
    all.extend(rows(w, "SELECT id || ' ' || label || ' ' || data FROM takeover_line ORDER BY id"));
    all.extend(rows(w, "SELECT folder FROM media_inside"));
    all.extend(rows(w, "SELECT source FROM file_part ORDER BY id"));
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn the_libraries_are_found_one_folder_lower_and_the_files_stay() {
    let (w, parent) = higher().await;
    let (old, downloads) = (places(&w), media::downloads(&w.root, None));
    w.db.write()
        .execute(
            "INSERT INTO file_part (library_id, path, source, size, modified, at) SELECT min(id), 'x', ?1, 1, 1, 1 FROM library",
            [downloads.join("torrents/one/x.mkv").to_str().unwrap()],
        )
        .unwrap();
    // As long as it is mounted as before, nothing is done.
    assert_eq!(follow(&w.db, &parent.join("house")).unwrap(), Followed::Same);
    assert!(places(&w).starts_with(&old));

    let disk = files_below(&parent);
    assert_eq!(follow(&w.db, &parent).unwrap(), Followed::Into("house".into()));
    assert_eq!(files_below(&parent), disk);
    assert_eq!(rows(&w, "SELECT folder FROM library ORDER BY 1"), ["house/Films", "house/Shows"]);
    let catalog = ar_catalog::Catalog::new(w.db.clone(), w.settings.clone(), w.db.path().parent().unwrap())
        .with_libraries_root(parent.clone());
    for library in catalog.libraries().unwrap() {
        assert!(catalog.library_path(&library).is_dir());
    }
    assert!(
        rows(&w, "SELECT data FROM takeover_line WHERE part = 'file' AND plan = 'take'")
            .iter()
            .all(|data| data.contains("\"folder\":\"house/"))
    );
    // At the next start it is as it is.
    assert_eq!(follow(&w.db, &parent).unwrap(), Followed::Same);

    // New libraries come beside the others, and the downloads are kept free of them.
    let new = catalog.create_library("Kids Films", "movie", "keep", 1).unwrap();
    assert_eq!(new.folder, "house/Kids Films");
    for folder in ["downloads", "house/downloads", "House/Downloads/films"] {
        let options = LibraryOptions { folder: Some(folder.into()), ..Default::default() };
        let error = catalog.create_library_with("No", "movie", "keep", 1, &options).unwrap_err().to_string();
        assert!(error.contains("unfinished downloads"), "{error}");
    }
    catalog.delete_library(new.id).unwrap();

    // And back again.
    assert_eq!(follow(&w.db, &parent.join("house")).unwrap(), Followed::OutOf("house".into()));
    assert!(places(&w).starts_with(&old));
    assert_eq!(rows(&w, "SELECT folder FROM media_inside"), Vec::<String>::new());
    assert_eq!(files_below(&parent), disk);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_of_downloads_are_found_in_their_new_place() {
    let (w, parent) = higher().await;
    // In a container the media folder has the same name as before, and something else in it.
    std::fs::rename(&parent, &w.root).unwrap();
    let name = |inside: Option<&str>| media::downloads(&w.root, inside).join("torrents/one");
    std::fs::create_dir_all(name(Some("house"))).unwrap();
    w.db.write()
        .execute(
            "INSERT INTO file_part (library_id, path, source, size, modified, at) SELECT min(id), 'x', ?1, 1, 1, 1 FROM library",
            [name(None).join("x.mkv").to_str().unwrap()],
        )
        .unwrap();
    let data = w.db.path().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(data.join("torrent-state")).unwrap();
    let notes = data.join("torrent-state/session.json");
    let elsewhere = "/somewhere/else/two";
    let write = json!({"torrents": {"0": {"info_hash": "aa", "output_folder": name(None)},
                                    "1": {"info_hash": "bb", "output_folder": elsewhere}}});
    std::fs::write(&notes, write.to_string()).unwrap();

    assert_eq!(follow(&w.db, &w.root).unwrap(), Followed::Into("house".into()));
    let source = name(Some("house")).join("x.mkv");
    assert_eq!(rows(&w, "SELECT source FROM file_part"), [source.to_str().unwrap()]);
    let downloads = media::downloads(&w.root, media::inside(&w.db).unwrap().as_deref());
    assert_eq!(follow_torrents(&data, &w.root, &downloads).unwrap(), 1);
    let now: serde_json::Value = serde_json::from_slice(&std::fs::read(&notes).unwrap()).unwrap();
    assert_eq!(now["torrents"]["0"]["output_folder"].as_str(), name(Some("house")).to_str());
    assert_eq!(now["torrents"]["1"]["output_folder"], elsewhere);
    assert_eq!(now["torrents"]["0"]["info_hash"], "aa");
    assert_eq!(follow_torrents(&data, &w.root, &downloads).unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_written_down_when_the_files_are_not_found() {
    let (w, parent) = higher().await;
    let old = places(&w);
    let house = parent.join("house");
    let lost = |why: &str| match follow(&w.db, &parent).unwrap() {
        Followed::Lost(says) => assert!(says.contains(why), "{says}"),
        other => panic!("{other:?}"),
    };
    // Another file under the same name.
    let film = house.join("Films").join(FILM);
    let is = std::fs::read(&film).unwrap();
    std::fs::write(&film, "something else").unwrap();
    lost("in no folder in it either");
    std::fs::write(&film, is).unwrap();
    // A library is not there.
    std::fs::rename(house.join("Shows"), parent.join("Shows away")).unwrap();
    lost("in no folder in it either");
    std::fs::rename(parent.join("Shows away"), house.join("Shows")).unwrap();
    // Two folders have them all: a copy somebody made.
    std::fs::create_dir(parent.join("copy")).unwrap();
    for folder in ["Films", "Shows"] {
        for (path, (bytes, ..)) in files_below(&house.join(folder)) {
            let path = parent.join("copy").join(folder).join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }
    lost("several folders");
    std::fs::remove_dir_all(parent.join("copy")).unwrap();
    // The disk is not connected.
    let empty = parent.with_file_name("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(follow(&w.db, &empty).unwrap(), Followed::Same);
    assert_eq!(follow(&w.db, &empty.join("not there")).unwrap(), Followed::Same);
    assert_eq!(places(&w), old);
    // Empty folders with the names of the libraries, as a start makes them, are in nobody's way.
    for folder in ["Films", "Shows"] {
        std::fs::create_dir(parent.join(folder)).unwrap();
    }
    assert_eq!(follow(&w.db, &parent).unwrap(), Followed::Into("house".into()));
}

// ----- the house ------------------------------------------------------------------------------

/// So many titles are here as a list, without a file, in the library of their kind, and their files are in the old
/// folders. Some in folders for children, though their titles are in the library for all.
const OLD: [(&str, bool, i64); 5] = [
    ("movies", true, 650),
    ("kids-movies", true, 250),
    ("tvshows", false, 160),
    ("kids-tvshows", false, 90),
    ("anime", false, 50),
];

/// Where AlphaReign has its own folders, and the old ones beside them.
async fn the_house() -> World {
    let w = world().await;
    std::fs::remove_dir_all(&w.root).unwrap();
    let mut libraries = BTreeMap::new();
    for (name, kind) in [
        ("Movies", "movie"),
        ("Kids Movies", "movie"),
        ("TV Shows", "series"),
        ("Kids TV Shows", "series"),
        ("Anime", "anime"),
        ("Movies for two", "movie"),
        ("Documentaries", "series"),
    ] {
        libraries.insert(name, w.catalog.create_library(name, kind, "keep", 1).unwrap().id);
    }
    // One film was fetched by AlphaReign, and is looked after by it.
    let film = w.catalog.add_movie(101, libraries["Movies"]).await.unwrap().id;
    let path = "Invented Film (1999)/Invented Film (1999) WEB-1080p.mkv";
    small(&w.root.join("Movies").join(path));
    let size = std::fs::metadata(w.root.join("Movies").join(path)).unwrap().len();
    let (mut radarr, mut sonarr) = (Vec::new(), Vec::new());
    {
        let mut conn = w.db.write();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) SELECT id, ?2, ?3, ?4, 1 FROM item WHERE title_id = ?1",
            params![film, libraries["Movies"], path, size as i64],
        )
        .unwrap();
        tx.execute("UPDATE item SET state = 'on_disk' WHERE title_id = ?1", [film]).unwrap();
        let mut apps = w.fake.apps.lock().unwrap();
        (apps.episodes, apps.episode_files) = Default::default();
        let mut id = 1000;
        for (folder, movie, many) in OLD {
            for n in 1..=many {
                id += 1;
                let name = format!("Made Up {folder} {n:04}");
                let (kind, source) = if movie { ("movie", "tmdb_movie") } else { ("series", "tvdb") };
                let library = libraries[if movie { "Movies" } else { "TV Shows" }];
                tx.execute(
                    "INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at) VALUES (?1, ?2, ?3, ?4, ?4, 2001, 1)",
                    params![id, kind, library, name],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO external_id (title_id, source, value) VALUES (?1, ?2, ?3)",
                    params![id, source, id.to_string()],
                )
                .unwrap();
                let base = format!("{name} (2001)/made.up.{folder}.{n}");
                let lay = |path: &str| {
                    let path = w.root.with_file_name("old").join(folder).join(path);
                    small(&path);
                    std::fs::metadata(path).unwrap().len()
                };
                lay(&format!("{base}.nfo"));
                let item = |episode: Option<i64>| {
                    tx.execute(
                        "INSERT INTO item (title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at)
                         VALUES (?1, ?2, ?3, ?4, 'A name', '2001-02-03', 'not_on_disk', 1)",
                        params![id, if movie { "movie" } else { "episode" }, episode.map(|_| 1), episode],
                    )
                    .unwrap();
                };
                if movie {
                    item(None);
                    let mut film = radarr_movie(id, &name, Some(&format!("{base}.mkv")));
                    film["movieFile"]["size"] = json!(lay(&format!("{base}.mkv")));
                    film["movieFile"]["path"] = json!(format!("/old/{folder}/{base}.mkv"));
                    film["rootFolderPath"] = json!(format!("/old/{folder}"));
                    film["monitored"] = json!(false);
                    radarr.push(film);
                    continue;
                }
                let (mut files, mut episodes) = (Vec::new(), Vec::new());
                for episode in 1..=2 {
                    item(Some(episode));
                    let path = format!("{base}.s01e{episode:02}.mkv");
                    let at = id * 10 + episode;
                    files.push(json!({"id": at, "path": format!("/old/{folder}/{path}"), "size": lay(&path),
                                      "dateAdded": "2018-03-01T00:00:00Z"}));
                    episodes.push(json!({"id": at, "seasonNumber": 1, "episodeNumber": episode, "episodeFileId": at}));
                }
                apps.episode_files.insert(id, files);
                apps.episodes.insert(id, episodes);
                sonarr.push(
                    json!({"id": id, "title": name, "tvdbId": id, "tmdbId": 0, "monitored": false, "seasons": [],
                    "seriesType": if folder == "anime" { "anime" } else { "standard" },
                    "rootFolderPath": format!("/old/{folder}"), "statistics": {"episodeFileCount": 2}}),
                );
            }
        }
        (apps.radarr, apps.sonarr) = (radarr, sonarr);
        apps.plex.clear();
        tx.commit().unwrap();
    }
    // It saw only its own folder so far. Now that is one of two.
    let parent = w.root.with_file_name("disk");
    std::fs::create_dir(&parent).unwrap();
    std::fs::rename(&w.root, parent.join("alphareign")).unwrap();
    std::fs::rename(w.root.with_file_name("old"), parent.join("media")).unwrap();
    std::fs::rename(&parent, &w.root).unwrap();
    w
}

#[tokio::test(flavor = "multi_thread")]
async fn a_house_with_old_folders_beside_its_own_moves_over() {
    let w = the_house().await;
    assert_eq!(follow(&w.db, &w.root).unwrap(), Followed::Into("alphareign".into()));
    let (disk, known) = (files_below(&w.root), w.count("SELECT count(*) FROM title"));
    let run = w.import().await;
    // Every title followed its files, and no file was left out.
    assert_eq!(w.count(&format!("SELECT count(*) FROM takeover_line WHERE run_id = {} AND plan = 'skip'", run.id)), 0);
    assert_eq!(files_below(&w.root), disk, "an import changes no file");
    assert_eq!(w.count("SELECT count(*) FROM title"), known);
    assert_eq!(w.count("SELECT count(*) FROM takeover_place"), 1200);
    assert_eq!(w.count("SELECT count(*) FROM media_file WHERE deleted_at IS NULL"), 1 + 900 + 600);
    for (folder, _, many) in OLD {
        let of = format!("FROM title t JOIN library l ON l.id = t.library_id WHERE l.folder = 'media/{folder}'");
        assert_eq!(w.count(&format!("SELECT count(*) {of}")), many, "{folder}");
    }

    let list = list_of(&w, &[]).await;
    let folders = list.summary.unwrap().folders;
    let names = |id: Option<i64>| id.map(|id| w.catalog.library(id).unwrap().name).unwrap_or_default();
    let into: BTreeMap<&str, String> = folders.iter().map(|f| (f.folder.as_str(), names(f.into))).collect();
    let shall = [
        ("media/anime", "Anime"),
        ("media/kids-movies", "Kids Movies"),
        ("media/kids-tvshows", "Kids TV Shows"),
        ("media/movies", "Movies"),
        ("media/tvshows", "TV Shows"),
    ];
    assert_eq!(into, shall.map(|(folder, name)| (folder, name.to_string())).into());
    assert!(folders.iter().all(|folder| folder.how.as_deref() == Some("renamed") && folder.stay == 0));
    assert!(Lists::new(w.db.clone()).get(list.id).unwrap().summary.unwrap().copies.is_empty());

    let data = w.db.path().to_path_buf();
    let s = Stand::open_at(&data, &w.root);
    let go = s.through(Only::Everything).await;
    assert_eq!((go.state.as_str(), go.titles.get("done")), ("done", Some(&1200)), "{:?}", go);
    s.nothing_is_lost();
    let new = s.disk();
    // Every file is there with every byte and its date, in the new libraries, and the old folders are gone.
    let bytes = |all: &BTreeMap<String, About>| {
        let mut all: Vec<About> = all.values().cloned().collect();
        all.sort();
        all
    };
    assert_eq!(bytes(&new), bytes(&disk));
    assert!(new.keys().all(|path| path.starts_with("alphareign/")));
    for (folder, _, many) in OLD {
        let name = shall.iter().find(|(old, _)| old.ends_with(&format!("/{folder}"))).unwrap().1;
        let of = format!("FROM title t JOIN library l ON l.id = t.library_id WHERE l.name = '{name}' AND t.id > 1000");
        assert_eq!(s.count(&format!("SELECT count(*) {of}")), many, "{name}");
        assert!(!s.root.join("media").join(folder).exists());
    }
    assert_eq!(s.count("SELECT count(*) FROM library"), 7);

    let undone = s.undone(go.id).await;
    assert_eq!(undone.titles.get("undone"), Some(&1200), "{undone:?}");
    assert!(s.disk() == disk);
    assert_eq!(s.count("SELECT count(*) FROM library"), 12);
    // And without the libraries of the old folders it is as it was before the import.
    for id in s.rows("SELECT CAST(id AS TEXT) FROM library WHERE folder LIKE 'media/%'") {
        let id: i64 = id.parse().unwrap();
        s.services.lifecycle.forget_library_titles(id, s.sam).unwrap();
        s.services.catalog.delete_library(id).unwrap();
    }
    assert_eq!(s.count("SELECT count(*) FROM title"), known);
    let of = "FROM title t JOIN library l ON l.id = t.library_id WHERE t.id > 1000";
    assert_eq!(s.count(&format!("SELECT count(*) {of} AND l.name = 'Movies'")), 900);
    assert_eq!(s.count(&format!("SELECT count(*) {of} AND l.name = 'TV Shows'")), 300);
    assert!(s.disk() == disk);
}
