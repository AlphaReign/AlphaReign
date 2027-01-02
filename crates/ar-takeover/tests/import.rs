//! Every way the import could change a file, a mark or something that is here, and what prevents it
//! (docs/takeover.md, part 1). Each test has the name its row has there.

mod world;

use ar_db::now;
use ar_db::rusqlite::params;
use ar_lifecycle::ItemState;
use ar_takeover::{Choice, Part, Plan, Runs};
use serde_json::json;
use world::*;

// ----- files --------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn files_stay_as_they_are_and_keep_their_date() {
    let w = world().await;
    w.file("Films/Named Film (2010)/Named.Film.2010.720p.mkv", 60);
    let before = w.on_the_disk();
    w.import().await;
    assert_eq!(w.on_the_disk(), before);
    let files = w.files();
    assert_eq!(files.len(), 5);
    // Radarr and Sonarr knew these earlier than Plex did. Nobody knows the last one but the disk.
    assert_eq!(files[&format!("Films/{FILM}")], ADDED);
    assert_eq!(files[&format!("Shows/{E1}")], ADDED);
    assert_eq!(files["Films/Named Film (2010)/Named.Film.2010.720p.mkv"], WRITTEN);
    assert_eq!(w.lifecycle.item_state(w.item("Invented Film", None)).unwrap(), ItemState::OnDisk);
    assert_eq!(w.title("Invented Film").files[0].quality.as_deref(), Some("Bluray-1080p"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_id_goes_before_a_name() {
    let w = world().await;
    // The folder says one film, and Radarr knows it is another.
    let file = "Named Film (2010)/Named.Film.2010.mkv";
    w.file(&format!("Films/{file}"), 60);
    w.fake.apps.lock().unwrap().radarr.push(radarr_movie(105, "Invented Film Again", Some(file)));
    // Sonarr counts two seasons where TMDB has one: its second season begins with TMDB's fourth episode.
    let long = "Long Show/Season 02/Long.Show.S02E01.mkv";
    w.file(&format!("Shows/{long}"), 20);
    {
        let mut apps = w.fake.apps.lock().unwrap();
        apps.sonarr.push(json!({"id": 2, "title": "Long Show", "tvdbId": 9002, "rootFolderPath": "/tv",
                                "statistics": {"episodeFileCount": 1}}));
        let (files, episodes) = sonarr_files(&[(2, 1, long)]);
        apps.episode_files.insert(2, files);
        apps.episodes.insert(2, episodes);
    }
    w.import().await;
    assert!(w.find("Named Film").is_none());
    assert_eq!(w.title("Invented Film Again").files[0].path, file);
    let long_show = w.title("Long Show");
    assert_eq!(long_show.files[0].item_id, w.item("Long Show", Some((1, 4))));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_files_of_one_name_are_not_guessed() {
    let w = world().await;
    // Radarr's path ends the same way as two files here, of the same size.
    w.file(&format!("Old/{FILM}"), 60);
    let run = w.preview().await;
    assert!(w.skipped(&run, Part::File, &format!("Films/{FILM}")).contains("fit"));
    assert_eq!(w.carry_out(&run).await.state, "done");
    let files = w.files();
    assert!(files.keys().all(|path| !path.ends_with(FILM)), "{files:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_with_a_file_keeps_it() {
    let w = world().await;
    w.import().await;
    let item = w.item("Invented Film", None);
    w.file("Films/Invented Film (1999)/Another.Invented.Film.1999.2160p.mkv", 90);
    let run = w.preview().await;
    let why = w.skipped(&run, Part::File, "Another.Invented");
    assert!(why.contains("which it keeps"), "{why}");
    assert_eq!(w.carry_out(&run).await.state, "done");
    let title = w.title("Invented Film");
    assert_eq!(title.files.len(), 1);
    assert_eq!((title.files[0].item_id, title.files[0].path.as_str()), (item, FILM));

    // Two files for one film in the same import: the one Radarr knows, and the other is listed.
    let w = world().await;
    w.file("Films/Invented Film (1999)/Another.Invented.Film.1999.2160p.mkv", 90);
    let run = w.preview().await;
    assert!(w.skipped(&run, Part::File, "Another.Invented").contains("gets another file"));
    w.carry_out(&run).await;
    assert_eq!(w.title("Invented Film").files[0].path, FILM);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_is_being_fetched_is_left_out() {
    let w = world().await;
    let library = w.catalog.create_library("Films", "movie", "keep", 1).unwrap();
    let title = w.catalog.add_movie(101, library.id).await.unwrap();
    w.lifecycle.request_title(w.sam, true, title.id).unwrap();
    let item = title.items[0].id;
    w.lifecycle.transition(item, ItemState::Downloading, None).unwrap();
    let run = w.preview().await;
    assert!(w.skipped(&run, Part::File, FILM).contains("is downloading"));
    w.carry_out(&run).await;
    assert!(w.title("Invented Film").files.is_empty());
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Downloading);
    assert!(!ar_db::hands_off::item(&w.db, item).unwrap(), "what AlphaReign fetches stays under its rules");
}

/// A title that is here as a name only, in a library of its own folder.
async fn listed(w: &World, tmdb: i64, library: i64) -> i64 {
    w.catalog.add_movie(tmdb, library).await.unwrap().id
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_title_follows_its_files() {
    let w = world().await;
    let mine = w.catalog.create_library("Mine", "movie", "keep", 1).unwrap();
    let id = listed(&w, 101, mine.id).await;
    let run = w.preview().await;
    let said = w.lines(&run, |f| f.part = Some(Part::Title));
    let line = said.iter().find(|l| l.label.starts_with("Invented Film")).unwrap();
    assert_eq!(line.plan, "take");
    let why = line.why.as_deref().unwrap();
    assert!(why.contains("without a file, in the library Mine") && why.contains("left alone from now on"), "{why}");
    w.import().await;
    let (title, films) = (w.title("Invented Film"), w.title("Made Up Film").library_id);
    assert_eq!((title.id, title.library_id), (id, films));
    assert_eq!(title.files.len(), 1);
    assert_eq!(w.files().len(), 4);
    assert!(w.importer.rename_plan(id).unwrap().steps.is_empty(), "it is left alone");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_that_followed_its_files_goes_back_when_their_library_is_taken_away() {
    let w = world().await;
    let mine = w.catalog.create_library("Mine", "movie", "keep", 1).unwrap();
    let id = listed(&w, 101, mine.id).await;
    let shape = |w: &World| {
        let conn = w.db.read().unwrap();
        conn.query_row(
            "SELECT t.library_id, i.state, (SELECT count(*) FROM media_file f WHERE f.item_id = i.id),
                    EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
               FROM title t JOIN item i ON i.title_id = t.id WHERE t.id = ?1",
            [id],
            |r| Ok::<(i64, String, i64, bool), _>((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };
    let before = (shape(&w), w.on_the_disk());
    w.import().await;
    assert_ne!(shape(&w), before.0);
    let films = w.title("Made Up Film").library_id.unwrap();
    w.lifecycle.forget_library_titles(films, w.sam).unwrap();
    w.catalog.delete_library(films).unwrap();
    assert_eq!((shape(&w), w.on_the_disk()), before);
    // The others came with the import, and go with its library.
    assert!(w.find("Made Up Film").is_none());
    assert_eq!(w.count("SELECT count(*) FROM takeover_place"), 0);
    // It can come in once more, with its watch mark.
    w.import().await;
    assert_eq!(w.title("Invented Film").files.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_with_files_here_and_there_goes_where_most_are() {
    let w = world().await;
    let mine = w.catalog.create_library("Mine", "series", "keep", 1).unwrap();
    w.catalog.add_series(201, mine.id).await.unwrap();
    // One episode lies in its own library, and two in the old folder.
    let other = "Invented Show/Season 02/Invented.Show.S02E01.720p.WEB.x264-GRP.mkv";
    w.file(&format!("Mine/{other}"), 20);
    {
        let (files, episodes) = sonarr_files(&[(1, 1, E1), (1, 2, E2), (2, 1, other)]);
        let mut apps = w.fake.apps.lock().unwrap();
        apps.episode_files.insert(1, files);
        apps.episodes.insert(1, episodes);
    }
    let run = w.preview().await;
    assert!(w.skipped(&run, Part::File, "S02E01").contains("most files of Invented Show (2015) are in another folder"));
    w.carry_out(&run).await;
    let title = w.title("Invented Show");
    assert_eq!(title.files.len(), 2);
    assert_ne!(title.library_id, Some(mine.id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_a_title_in_another_library_is_left_out() {
    let w = world().await;
    let library = w.catalog.create_library("Mine", "movie", "keep", 1).unwrap();
    let id = listed(&w, 101, library.id).await;
    // Somebody asks for it, so it is not idle.
    w.db.write()
        .execute("INSERT INTO request (title_id, user_id, created_at) VALUES (?1, ?2, 1)", [id, w.sam])
        .unwrap();
    let run = w.preview().await;
    assert!(w.skipped(&run, Part::File, FILM).contains("is in the library Mine"));
    w.carry_out(&run).await;
    let title = w.title("Invented Film");
    assert!(title.files.is_empty());
    assert_eq!(title.library_id, Some(library.id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_is_not_there_stops_the_import() {
    let w = world().await;
    let run = w.preview().await;
    std::fs::rename(w.root.join("Shows"), w.root.join("elsewhere")).unwrap();
    std::fs::create_dir(w.root.join("Shows")).unwrap();
    let run = w.carry_out(&run).await;
    assert_eq!(run.state, "stopped");
    assert!(run.error.unwrap().contains("The folder Shows is not there, or it is empty"));
    assert_eq!(w.count("SELECT count(*) FROM title"), 0, "nothing was begun");
    assert_eq!(w.count("SELECT count(*) FROM library"), 0);

    // The disk is back: it goes on.
    std::fs::remove_dir(w.root.join("Shows")).unwrap();
    std::fs::rename(w.root.join("elsewhere"), w.root.join("Shows")).unwrap();
    let run = w.runs.get(run.id).unwrap();
    assert_eq!(w.carry_out(&run).await.state, "done");
    assert_eq!(w.files().len(), 4);

    // No file at all: the preview does not even begin to compare.
    std::fs::rename(&w.root, w.root.with_extension("away")).unwrap();
    std::fs::create_dir(&w.root).unwrap();
    let run = w.preview_of(&w.everything()).await;
    assert_eq!(run.state, "failed");
    assert!(run.error.unwrap().contains("There is no video in the media folder"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_replaced_by_the_old_app_is_followed() {
    let w = world().await;
    w.import().await;
    let item = w.item("Invented Film", None);
    // Radarr took a better one in its place.
    std::fs::remove_file(w.root.join("Films").join(FILM)).unwrap();
    let better = "Invented Film (1999)/Invented.Film.1999.2160p.BluRay.x265-NEW.mkv";
    w.file(&format!("Films/{better}"), 90);
    {
        let mut apps = w.fake.apps.lock().unwrap();
        apps.radarr[0] = radarr_movie(101, "Invented Film", Some(better));
        apps.radarr[0]["movieFile"]["size"] = json!(90 * MIB);
    }
    w.plex_film(plex_movie(101, "Invented Film", better));
    let before = w.on_the_disk();
    w.import().await;
    assert_eq!(w.on_the_disk(), before);
    let files = w.title("Invented Film").files;
    let now: Vec<&str> = files.iter().filter(|f| f.deleted_at.is_none()).map(|f| f.path.as_str()).collect();
    assert_eq!(now, [better]);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    assert!(ar_db::hands_off::item(&w.db, item).unwrap());
}

// ----- watch marks --------------------------------------------------------------------------

fn asked_yesterday(w: &World) {
    w.db.write().execute("UPDATE request SET created_at = created_at - 86400, watched_from = 0", []).unwrap();
}

/// Somebody asked for the film in a just-in-time library, and saw it long ago at Plex.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_mark_starts_no_delete_delay() {
    let w = world().await;
    let library = w.catalog.create_library("Films", "movie", "jit", 1).unwrap();
    let title = w.catalog.add_movie(101, library.id).await.unwrap();
    let item = title.items[0].id;
    w.lifecycle.request_title(w.sam, true, title.id).unwrap();
    asked_yesterday(&w);
    w.importer.scan_library(library.id).await.unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    w.plex_film(viewed(plex_movie(101, "Invented Film", FILM), 3, SEEN, None));
    w.import().await;
    assert_eq!(w.mark(w.sam, item), Some((SEEN, true)));
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk, "no delete delay began");
    w.db.write().execute("UPDATE item SET state_changed_at = 0", []).unwrap();
    w.lifecycle.sweep().unwrap();
    assert!(w.root.join("Films").join(FILM).exists());
    // The look every minute afterwards does not change that either.
    w.servers.link_library(w.plex, library.id, Some("1")).unwrap();
    w.servers.sync_watched().await.unwrap();
    assert_eq!(w.mark(w.sam, item), Some((SEEN, true)));
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_mark_fetches_nothing() {
    let w = world().await;
    let library = w.catalog.create_library("Shows", "series", "jit", 1).unwrap();
    w.catalog.set_type_settings(library.id, &Default::default()).unwrap();
    w.db.write().execute("UPDATE library SET keep_ahead = 2", []).unwrap();
    let title = w.catalog.add_series(201, library.id).await.unwrap();
    w.lifecycle.request_title(w.sam, true, title.id).unwrap();
    w.importer.scan_library(library.id).await.unwrap();
    asked_yesterday(&w);
    let wanted = |w: &World| w.count("SELECT count(*) FROM item WHERE state = 'wanted'");
    w.lifecycle.top_up_all(None).unwrap();
    let before = wanted(&w);
    w.plex_has("owner-token", |item| viewed(item, 1, SEEN, None));
    w.import().await;
    assert_eq!(w.mark(w.sam, w.item("Invented Show", Some((1, 2)))), Some((SEEN, true)));
    w.lifecycle.top_up_all(None).unwrap();
    assert_eq!(wanted(&w), before, "the request did not move on");
    // A viewing of today does move it on.
    w.lifecycle.record_watched(w.sam, w.item("Invented Show", Some((1, 2))), now() + 5, None).unwrap();
    assert!(wanted(&w) > before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_later_request_goes_on_where_the_person_was() {
    let w = world().await;
    let library = w.catalog.create_library("Shows", "series", "jit", 1).unwrap();
    w.db.write().execute("UPDATE library SET keep_ahead = 2", []).unwrap();
    // AlphaReign looks after the series already, so that it can be asked for. Kim has the first two seen at Plex.
    let title = w.catalog.add_series(201, library.id).await.unwrap();
    w.lifecycle.request_title(w.sam, true, title.id).unwrap();
    w.kim_on_plex();
    w.plex_has("kim-token", |item| viewed(item, 1, SEEN, None));
    w.import().await;
    let request = w.lifecycle.request_title(w.kim, false, title.id).unwrap();
    let first = w.item("Invented Show", Some((1, 1)));
    let third = w.item("Invented Show", Some((1, 3)));
    assert!(!request.item_ids.contains(&first), "{:?}", request.item_ids);
    assert!(request.item_ids.contains(&third), "{:?}", request.item_ids);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_mark_never_replaces_a_newer_one() {
    let w = world().await;
    w.import().await;
    let item = w.item("Invented Film", None);
    let today = now() - 100;
    w.lifecycle.record_watched(w.sam, item, today, None).unwrap();
    w.plex_film(viewed(plex_movie(101, "Invented Film", FILM), 2, SEEN, None));
    w.import().await;
    assert_eq!(w.mark(w.sam, item), Some((today, false)));
    // Of two old ones the newer stays, whichever server gave it.
    let other = w.item("Made Up Film", None);
    w.plex_has("owner-token", |i| viewed(i, 2, SEEN, None));
    w.import().await;
    assert_eq!(w.mark(w.sam, other), Some((SEEN, true)));
    w.servers.link_account(w.jellyfin, w.sam, Some(("j1", "sam"))).unwrap();
    let jelly = json!({"Id": "9", "Name": "Made Up Film", "ProviderIds": {"Tmdb": "102"}, "DateCreated": "2018-03-01T00:00:00Z",
        "Path": format!("/media/Films/{FILM2}"), "UserData": {"Played": true, "PlayCount": 1, "LastPlayedDate": "2016-01-01T00:00:00Z"}});
    w.fake.apps.lock().unwrap().jellyfin.insert(("j1".into(), "Movie".into()), vec![jelly]);
    let run = w.preview_of(&Choice { apps: vec![], servers: vec![w.jellyfin] }).await;
    w.carry_out(&run).await;
    assert_eq!(w.mark(w.sam, other), Some((SEEN, true)));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_resume_point_never_replaces_a_newer_one() {
    let w = world().await;
    w.plex_has("owner-token", |item| viewed(item, 0, SEEN, Some(600)));
    w.import().await;
    let (film, other) = (w.item("Invented Film", None), w.item("Made Up Film", None));
    assert_eq!(w.resume(w.sam, film), Some((600.0, SEEN)));
    assert_eq!(w.mark(w.sam, film), None, "begun is not watched");
    // Here they went on, and saw the other one to its end.
    let today = now() - 100;
    w.db.write()
        .execute("UPDATE play_position SET position = 900, updated_at = ?1 WHERE item_id = ?2", [today, film])
        .unwrap();
    w.lifecycle.record_watched(w.sam, other, today, None).unwrap();
    assert_eq!(w.resume(w.sam, other), None);
    w.plex_has("owner-token", |item| viewed(item, 0, SEEN + 500, Some(700)));
    w.import().await;
    assert_eq!(w.resume(w.sam, film), Some((900.0, today)));
    assert_eq!(w.resume(w.sam, other), None);
    // A newer one at Plex is taken.
    w.plex_film(viewed(plex_movie(101, "Invented Film", FILM), 0, today + 50, Some(1200)));
    w.import().await;
    assert_eq!(w.resume(w.sam, film), Some((1200.0, today + 50)));
}

#[tokio::test(flavor = "multi_thread")]
async fn watched_and_begun_again_shows_up_to_go_on_with() {
    let w = world().await;
    w.plex_film(viewed(plex_movie(101, "Invented Film", FILM), 4, SEEN, Some(600)));
    w.import().await;
    let item = w.item("Invented Film", None);
    assert_eq!(w.mark(w.sam, item), Some((SEEN - 1, true)));
    assert_eq!(w.resume(w.sam, item), Some((600.0, SEEN)));
    assert_eq!(w.count("SELECT plays FROM play_elsewhere"), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mark_taken_off_here_does_not_come_back() {
    let w = world().await;
    let film = |at| viewed(plex_movie(101, "Invented Film", FILM), 1, at, None);
    w.plex_film(film(SEEN));
    w.import().await;
    let item = w.item("Invented Film", None);
    w.lifecycle.record_unwatched(w.sam, item).unwrap();
    let run = w.preview().await;
    assert!(w.lines(&run, |f| f.plan = Some(Plan::Take)).is_empty());
    w.carry_out(&run).await;
    assert_eq!(w.mark(w.sam, item), None);
    // The library the import made is tied to Plex, so the look every minute sees it too.
    w.servers.sync_watched().await.unwrap();
    assert_eq!(w.mark(w.sam, item), None);
    // Watched once more there: that is new.
    w.plex_film(film(SEEN + 1000));
    w.import().await;
    assert_eq!(w.mark(w.sam, item), Some((SEEN + 1000, true)));
}

#[tokio::test(flavor = "multi_thread")]
async fn each_person_gets_their_own_marks() {
    let w = world().await;
    w.kim_on_plex();
    w.plex_film(viewed(plex_movie(101, "Invented Film", FILM), 1, SEEN, None));
    w.plex_has("kim-token", |item| if item["ratingKey"] == "102" { viewed(item, 1, SEEN + 5, None) } else { item });
    let run = w.import().await;
    let (film, other) = (w.item("Invented Film", None), w.item("Made Up Film", None));
    assert_eq!((w.mark(w.sam, film), w.mark(w.sam, other)), (Some((SEEN, true)), None));
    assert_eq!((w.mark(w.kim, film), w.mark(w.kim, other)), (None, Some((SEEN + 5, true))));
    let who: Vec<String> = w.lines(&run, |f| f.part = Some(Part::Mark)).into_iter().map(|l| l.shown).collect();
    assert_eq!(who, ["kim", "sam"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_viewing_after_the_import_counts() {
    let w = world().await;
    w.plex_film(viewed(plex_movie(101, "Invented Film", FILM), 1, SEEN, None));
    w.import().await;
    let item = w.item("Invented Film", None);
    assert_eq!(w.mark(w.sam, item), Some((SEEN, true)));
    let later = now() + 10;
    w.plex_film(viewed(plex_movie(101, "Invented Film", FILM), 2, later, None));
    w.servers.sync_watched().await.unwrap();
    assert_eq!(w.mark(w.sam, item), Some((later, false)));
    // Marked by hand here, the other one is no history either.
    let other = w.item("Made Up Film", None);
    w.lifecycle.record_history(w.sam, other, SEEN).unwrap();
    w.lifecycle.mark_watched_many(w.sam, w.find("Made Up Film").unwrap(), &[other], true).unwrap();
    assert!(!w.mark(w.sam, other).unwrap().1);
}

// ----- what is there already ----------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn what_is_there_already_is_not_changed() {
    let w = world().await;
    let library = w.catalog.create_library("Our films", "movie", "jit", 2).unwrap();
    w.db.write().execute("UPDATE library SET folder = 'Films', preferences = '[\"GRP\"]'", []).unwrap();
    let title = w.catalog.add_movie(101, library.id).await.unwrap();
    w.lifecycle.request_title(w.kim, false, title.id).unwrap();
    w.db.write().execute("UPDATE title SET overview = 'Ours', added_at = 5", []).unwrap();
    let before = w.everything_known();
    w.import().await;
    // That one is counted from the files, for the order of "recently added".
    w.db.write().execute("UPDATE title SET newest_file = NULL", []).unwrap();
    let after = w.everything_known();
    for table in ["setting", "request", "quality_profile", "user"] {
        assert_eq!(before[table], after[table], "{table}");
    }
    for table in ["library", "title", "external_id"] {
        for row in &before[table] {
            assert!(after[table].contains(row), "{table} changed: {row}\nnow {:#?}", after[table]);
        }
    }
    // The film got its file, and that file is the old app's. The title stays AlphaReign's.
    let item = w.item("Invented Film", None);
    assert!(ar_db::hands_off::item(&w.db, item).unwrap());
    assert!(ar_db::hands_off::whole_title(&w.db, title.id).unwrap().is_none());
    // The other one is new, and all of it is left alone.
    assert!(ar_db::hands_off::whole_title(&w.db, w.find("Made Up Film").unwrap()).unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_without_a_library_gets_one() {
    let w = world().await;
    w.catalog.create_library("Mine", "movie", "keep", 2).unwrap();
    w.import().await;
    let libraries = w.catalog.libraries().unwrap();
    let of = |folder: &str| libraries.iter().find(|l| l.folder == folder).unwrap();
    assert_eq!((of("Films").kind.as_str(), of("Films").retention.as_str()), ("movie", "keep"));
    assert_eq!((of("Films").is_default, of("Films").quality_profile_id), (false, 2));
    assert_eq!((of("Shows").kind.as_str(), of("Shows").is_default), ("series", true));
    // Plex shows the same folder, so that what is watched there later keeps coming in.
    let links = w.servers.get(w.plex).unwrap().links;
    let key = |id: i64| links.iter().find(|l| l.library_id == id).map(|l| l.server_key.clone());
    assert_eq!((key(of("Films").id).as_deref(), key(of("Shows").id).as_deref()), (Some("1"), Some("2")));
    // A film Radarr waits for comes too, and nobody fetches it.
    let waiting = w.title("Waiting Film");
    assert!(waiting.files.is_empty());
    assert_eq!(waiting.items[0].state, "not_on_disk");
    assert!(w.lifecycle.request_title(w.sam, true, waiting.id).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_known_before_stays_under_its_rules() {
    let w = world().await;
    let library = w.catalog.create_library("Films", "movie", "keep", 1).unwrap();
    w.catalog.add_movie(101, library.id).await.unwrap();
    w.importer.scan_library(library.id).await.unwrap();
    let item = w.item("Invented Film", None);
    w.db.write().execute("UPDATE media_file SET added_at = 77", []).unwrap();
    w.import().await;
    assert_eq!(w.files()[&format!("Films/{FILM}")], 77);
    assert!(!ar_db::hands_off::item(&w.db, item).unwrap());
}

// ----- runs ---------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn an_import_that_was_broken_off_goes_on() {
    let whole = world().await;
    whole.plex_has("owner-token", |item| viewed(item, 2, SEEN, Some(60)));
    whole.import().await;
    let marks = "SELECT count(*) FROM watch_state WHERE history_at IS NOT NULL";
    assert_eq!((whole.files().len(), whole.count(marks)), (4, 4));

    // Broken off after each line in turn, and begun anew each time as after a restart.
    let w = world().await;
    w.plex_has("owner-token", |item| viewed(item, 2, SEEN, Some(60)));
    let run = w.preview().await;
    let open = "SELECT count(*) FROM takeover_line WHERE plan = 'take' AND result IS NULL";
    let mut left = w.count(open);
    while left > 0 {
        w.db.write()
            .execute_batch(
                "CREATE TEMP TRIGGER stop AFTER UPDATE OF result ON takeover_line BEGIN
                 UPDATE takeover_run SET state = 'stopped'; END;",
            )
            .unwrap();
        w.carry_out(&run).await;
        w.db.write().execute_batch("DROP TRIGGER stop").unwrap();
        assert_eq!(w.count(open), left - 1);
        left -= 1;
    }
    assert_eq!(w.carry_out(&run).await.state, "done");
    assert_eq!(w.files(), whole.files());
    assert_eq!(w.count(marks), 4);

    // The server stopped within a line: after its work and before the line was ticked off.
    w.db.write()
        .execute_batch("UPDATE takeover_line SET result = NULL; UPDATE takeover_run SET state = 'stopped'")
        .unwrap();
    let before = w.everything_known();
    assert_eq!(w.carry_out(&run).await.state, "done");
    let after = w.everything_known();
    for table in ["title", "item", "media_file", "watch_state", "play_position", "play_elsewhere", "library"] {
        assert_eq!(before[table], after[table], "{table}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_does_not_answer_stops_the_preview() {
    for (app, name) in [("radarr", "Radarr"), ("plex", "Den")] {
        let w = world().await;
        w.fake.apps.lock().unwrap().down.insert(app);
        let run = w.preview_of(&w.everything()).await;
        assert_eq!(run.state, "failed");
        assert!(run.error.as_deref().unwrap().starts_with(&format!("{name} could not be read")), "{:?}", run.error);
        assert!(w.runs.start(run.id).is_err());
        assert!(w.lines(&run, |_| {}).is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_changed_since_the_preview_is_listed() {
    let w = world().await;
    let run = w.preview().await;
    std::fs::remove_file(w.root.join("Films").join(FILM)).unwrap();
    let run = w.carry_out(&run).await;
    assert_eq!(run.state, "done");
    let failed = w.lines(&run, |f| f.failed = true);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].note.as_deref(), Some("the file is not there any more"));
    assert_eq!(w.files().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_run_changes_nothing() {
    let w = world().await;
    w.kim_on_plex();
    w.plex_has("owner-token", |item| viewed(item, 2, SEEN, Some(60)));
    w.plex_has("kim-token", |item| viewed(item, 1, SEEN, None));
    w.import().await;
    let before = w.everything_known();
    let run = w.preview().await;
    assert!(w.lines(&run, |f| f.plan = Some(Plan::Take)).is_empty());
    assert_eq!(w.lines(&run, |f| (f.part, f.plan) = (Some(Part::File), Some(Plan::Here))).len(), 4);
    assert_eq!(w.carry_out(&run).await.state, "done");
    assert_eq!(w.everything_known(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_import_runs() {
    let w = world().await;
    let first = w.runs.preview(w.sam, &w.everything()).unwrap();
    assert!(w.runs.preview(w.sam, &w.everything()).is_err());
    w.takeover.work(first.id).await.unwrap();
    w.runs.start(first.id).unwrap();
    assert!(w.runs.preview(w.sam, &w.everything()).is_err());
    assert!(w.runs.start(first.id).is_err());
    // Stopped, it can go on, until a newer preview takes its place.
    w.runs.stop(first.id).unwrap();
    let second = w.preview().await;
    assert!(w.runs.start(first.id).is_err());
    assert_eq!(w.carry_out(&second).await.state, "done");
    // The last ten are kept.
    for _ in 0..12 {
        w.preview_of(&Choice { apps: vec![w.radarr], servers: vec![] }).await;
    }
    assert_eq!(w.runs.list().unwrap().len(), 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_that_is_stopped_writes_no_plan() {
    let w = world().await;
    let run = w.runs.preview(w.sam, &w.everything()).unwrap();
    w.runs.stop(run.id).unwrap();
    assert_eq!(w.takeover.work(run.id).await.unwrap().state, "failed");
    assert!(w.runs.start(run.id).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_writes_nothing_but_its_plan() {
    let w = world().await;
    w.plex_has("owner-token", |item| viewed(item, 2, SEEN, Some(60)));
    let (known, disk) = (w.everything_known(), w.on_the_disk());
    let run = w.preview().await;
    assert!(!w.lines(&run, |f| f.plan = Some(Plan::Take)).is_empty());
    assert_eq!(w.everything_known(), known);
    assert_eq!(w.on_the_disk(), disk);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_apps_are_only_read() {
    let w = world().await;
    w.kim_on_plex();
    w.servers.link_account(w.jellyfin, w.kim, Some(("j1", "kim"))).unwrap();
    w.plex_has("owner-token", |item| viewed(item, 2, SEEN, Some(60)));
    let mut all = w.everything();
    all.servers.push(w.jellyfin);
    let run = w.preview_of(&all).await;
    assert_eq!(w.carry_out(&run).await.state, "done");
    let seen = w.fake.seen.lock().unwrap().clone();
    assert!(seen.len() > 10);
    assert!(seen.iter().all(|request| request.starts_with("GET ")), "{seen:?}");
    assert!(seen.iter().all(|request| !request.contains("refresh")), "no app is asked to look again: {seen:?}");
}

// ----- the preview itself -------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_says_what_does_not_match_and_why() {
    let w = world().await;
    w.file("Shows/Invented Show/Season 02/behind the scenes.mkv", 20);
    w.file("Films/Nobody Knows This (1950)/it.mkv", 60);
    w.file("loose.mkv", 60);
    {
        let mut apps = w.fake.apps.lock().unwrap();
        apps.radarr.push(radarr_movie(104, "Named Film", Some("Named Film (2010)/elsewhere.mkv")));
        apps.radarr.push(json!({"id": 7, "title": "No Ids At All", "tmdbId": 0, "hasFile": false}));
        let mut loose = radarr_movie(105, "Invented Film Again", Some("loose.mkv"));
        loose["movieFile"]["path"] = json!("/movies/loose.mkv");
        apps.radarr.push(loose);
    }
    w.plex_film(viewed(plex_movie(999, "Only At Plex", "nowhere/x.mkv"), 1, SEEN, None));
    let run = w.preview().await;
    assert!(w.skipped(&run, Part::File, "behind the scenes").contains("does not say which episode"));
    assert!(w.skipped(&run, Part::File, "Nobody Knows This").contains("TMDB has no title"));
    assert!(w.skipped(&run, Part::File, "loose.mkv").contains("straight in the media folder"));
    assert!(w.skipped(&run, Part::File, "Named Film").contains("does not find in the media folder"));
    assert!(w.skipped(&run, Part::Title, "No Ids At All").contains("no TMDB, TVDB or IMDb id"));
    let counts = w.runs.counts(run.id).unwrap();
    let films = counts.iter().find(|c| c.part == "file" && c.plan == "take" && c.shown == "Films").unwrap();
    assert_eq!((films.lines, films.bytes), (2, 120 * MIB as i64));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mark_without_a_date_gets_the_day_the_item_was_added() {
    let w = world().await;
    w.servers.link_account(w.jellyfin, w.sam, Some(("j1", "sam"))).unwrap();
    let film = json!({"Id": "9", "Name": "Invented Film", "ProviderIds": {"Tmdb": "101"}, "DateCreated": "2018-03-01T00:00:00Z",
        "Path": format!("/media/Films/{FILM}"), "UserData": {"Played": true, "PlayCount": 0}});
    {
        let mut apps = w.fake.apps.lock().unwrap();
        apps.jellyfin.insert((String::new(), "Movie".into()), vec![film.clone()]);
        apps.jellyfin.insert(("j1".into(), "Movie".into()), vec![film]);
    }
    let jellyfin = Choice { apps: vec![], servers: vec![w.jellyfin] };
    let run = w.preview_of(&jellyfin).await;
    assert_eq!(w.carry_out(&run).await.state, "done");
    assert_eq!(w.mark(w.sam, w.item("Invented Film", None)), Some((ADDED, true)));
    let run = w.preview_of(&jellyfin).await;
    assert!(w.lines(&run, |f| f.plan = Some(Plan::Take)).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_left_alone_is_not_requested_from_the_list_of_sonarr() {
    let w = world().await;
    w.import().await;
    let sources = ar_sources::Sources::new(w.db.clone(), w.catalog.clone(), w.lifecycle.clone(), w.importer.clone());
    let report = sources.import_app(w.radarr, w.sam, ar_sources::ImportMode::Requested).await.unwrap();
    assert_eq!(report.requested, 0);
    assert!(
        report.skipped.iter().any(|(what, why)| what == "Waiting Film" && why.contains("left alone")),
        "{report:?}"
    );
    assert_eq!(w.count("SELECT count(*) FROM request"), 0);
    assert_eq!(w.count("SELECT count(*) FROM item WHERE state = 'wanted'"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_found_later_in_an_imported_folder_is_left_alone_too() {
    let w = world().await;
    w.import().await;
    w.file("Shows/Invented Show/Season 01/Invented.Show.S01E03.mkv", 20);
    let library = w.catalog.libraries().unwrap().into_iter().find(|l| l.folder == "Shows").unwrap();
    assert_eq!(w.importer.scan_library(library.id).await.unwrap().added, 1);
    assert!(ar_db::hands_off::item(&w.db, w.item("Invented Show", Some((1, 3)))).unwrap());
    assert_eq!(w.files()["Shows/Invented Show/Season 01/Invented.Show.S01E03.mkv"], WRITTEN);
}

/// The plan goes with the user who made it, and a job for a run that is over does nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_for_a_run_that_is_over_does_nothing() {
    let w = world().await;
    let run = w.import().await;
    let before = w.everything_known();
    assert_eq!(w.takeover.work(run.id).await.unwrap().state, "done");
    assert_eq!(w.everything_known(), before);
    w.db.write().execute("DELETE FROM user WHERE id = ?1", params![w.kim]).unwrap();
    assert_eq!(Runs::new(w.db.clone()).list().unwrap().len(), 1);
}
