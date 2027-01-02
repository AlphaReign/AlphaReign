//! The just-in-time rules, run against a real database and real files.

use std::path::PathBuf;

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, Lifecycle, LifecycleError};
use serde_json::json;

struct World {
    db: Db,
    settings: Settings,
    jobs: Jobs,
    catalog: Catalog,
    lifecycle: Lifecycle,
    data_dir: PathBuf,
}

fn world(jit: bool) -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("jit.enabled", json!(jit)).unwrap();
    // How full the disk of the machine is must not decide a test.
    settings.set("storage.min_free_gb", json!(0)).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let lifecycle = Lifecycle::new(db.clone(), settings.clone(), jobs.clone(), catalog.clone());
    World { db, settings, jobs, catalog, lifecycle, data_dir }
}

impl World {
    /// What gives files their names.
    fn importer(&self) -> ar_import::Importer {
        ar_import::Importer::new(self.db.clone(), self.jobs.clone(), self.catalog.clone(), self.lifecycle.clone())
    }

    fn user(&self, name: &str, role: &str) -> i64 {
        let conn = self.db.write();
        conn.execute("INSERT INTO user (username, role, created_at) VALUES (?1, ?2, ?3)", params![name, role, now()])
            .unwrap();
        conn.last_insert_rowid()
    }

    fn library(&self, name: &str, retention: &str) -> i64 {
        self.catalog.create_library(name, "movie", retention, 1).unwrap().id
    }

    /// A movie with its one item. Returns (title id, item id).
    fn movie(&self, name: &str, library_id: i64) -> (i64, i64) {
        let conn = self.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, added_at) VALUES ('movie', ?1, ?2, ?2, ?3)",
            params![library_id, name, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO item (title_id, kind, name, state_changed_at) VALUES (?1, 'movie', ?2, ?3)",
            params![title, name, now()],
        )
        .unwrap();
        (title, conn.last_insert_rowid())
    }

    /// Pretend the item was downloaded and imported: a real file plus its row.
    fn import(&self, item: i64, library: &str, library_id: i64, relative: &str) -> PathBuf {
        let path = self.data_dir.join("libraries").join(library).join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0u8; 2048]).unwrap();
        self.db
            .write()
            .execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (?1, ?2, ?3, 2048, ?4)",
                params![item, library_id, relative, now()],
            )
            .unwrap();
        self.lifecycle.transition(item, ItemState::Downloading, None).unwrap();
        self.lifecycle.transition(item, ItemState::OnDisk, None).unwrap();
        path
    }

    /// A series with `aired` episodes in season 1, one episode that airs in 2099, and one special.
    /// Returns (title id, item ids of the aired episodes in order).
    fn series(&self, name: &str, library_id: i64, aired: usize, status: &str) -> (i64, Vec<i64>) {
        let conn = self.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, status, added_at) VALUES ('series', ?1, ?2, ?2, ?3, ?4)",
            params![library_id, name, status, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        let add = |season: i64, episode: i64, date: &str| {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, air_date, state_changed_at)
                 VALUES (?1, 'episode', ?2, ?3, ?4, ?5)",
                params![title, season, episode, date, now()],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        add(0, 1, "2020-01-01");
        let items = (1..=aired as i64).map(|e| add(1, e, "2020-01-01")).collect();
        add(1, aired as i64 + 1, "2099-01-01");
        (title, items)
    }

    fn series_library(&self, name: &str, retention: &str) -> i64 {
        self.catalog.create_library(name, "series", retention, 1).unwrap().id
    }

    fn states(&self, items: &[i64]) -> Vec<&'static str> {
        items.iter().map(|i| self.lifecycle.item_state(*i).unwrap().as_str()).collect()
    }

    fn queued(&self, kind: &str) -> usize {
        self.jobs.list(100).unwrap().iter().filter(|j| j.kind == kind && j.state == "queued").count()
    }
}

#[test]
fn request_watch_delete_and_request_again() {
    let w = world(true);
    let (ana, ben) = (w.user("ana", "user"), w.user("ben", "user"));
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Heat", library);

    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(request.item_ids, vec![item]);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Wanted);
    assert_eq!(w.queued("search_item"), 1);
    // Asking twice gives the same request and no second search.
    assert_eq!(w.lifecycle.request_title(ana, false, title).unwrap().id, request.id);
    assert_eq!(w.queued("search_item"), 1);

    let file = w.import(item, "Now", library, "Heat (1995)/Heat (1995).mkv");

    // Someone else watching does not start the delete delay.
    w.lifecycle.record_watched(ben, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);

    // The requester watching does, but the file stays for the delay (24 hours by default).
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Watched);
    assert_eq!(w.lifecycle.sweep().unwrap().deleted_files, 0);
    assert!(file.exists());

    // Once the delay has passed the file goes and the metadata stays.
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    let report = w.lifecycle.sweep().unwrap();
    assert_eq!((report.deleted_files, report.freed_bytes), (1, 2048));
    assert!(!file.exists());
    assert!(!file.parent().unwrap().exists(), "the empty movie folder is removed");
    assert!(w.data_dir.join("libraries/Now").exists(), "the library folder stays");
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Deleted);

    let detail = w.catalog.title(title).unwrap();
    assert_eq!(detail.name, "Heat");
    assert!(detail.files[0].deleted_at.is_some());
    assert_eq!(w.lifecycle.request(request.id).unwrap().state, "done");
    assert_eq!(w.queued("library_changed"), 1);
    let kinds: Vec<String> = w.lifecycle.history(20).unwrap().into_iter().map(|h| h.kind).collect();
    assert_eq!(kinds, ["deleted", "watched", "watched", "requested"]);

    // A deleted title can be requested again, by anyone.
    let again = w.lifecycle.request_title(ben, false, title).unwrap();
    assert_ne!(again.id, request.id);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Wanted);
}

#[test]
fn a_keep_library_never_deletes() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Alien", library);
    w.lifecycle.request_title(ana, false, title).unwrap();
    let file = w.import(item, "Films", library, "Alien (1979)/Alien.mkv");

    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    assert_eq!(w.lifecycle.sweep().unwrap().deleted_files, 0);
    assert!(file.exists());
}

#[test]
fn turning_the_switch_off_keeps_files_that_were_waiting_to_be_deleted() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Ran", library);
    w.lifecycle.request_title(ana, false, title).unwrap();
    let file = w.import(item, "Now", library, "Ran (1985)/Ran.mkv");
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Watched);

    w.settings.set("jit.enabled", json!(false)).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    let report = w.lifecycle.sweep().unwrap();
    assert_eq!((report.deleted_files, report.kept_after_switch_off), (0, 1));
    assert!(file.exists());
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
}

#[test]
fn taking_back_the_played_mark_stops_the_deletion() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Ikiru", library);
    w.lifecycle.request_title(ana, false, title).unwrap();
    let file = w.import(item, "Now", library, "Ikiru.mkv");
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    w.lifecycle.record_unwatched(ana, item).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    assert_eq!(w.lifecycle.sweep().unwrap().deleted_files, 0);
    assert!(file.exists());
}

#[test]
fn the_active_title_limit_applies_to_users_in_just_in_time_libraries_only() {
    let w = world(true);
    let (ana, admin) = (w.user("ana", "user"), w.user("root", "admin"));
    w.settings.set("requests.active_title_limit", json!(1)).unwrap();
    let jit = w.library("Now", "jit");
    let keep = w.library("Films", "keep");
    let (a, _) = w.movie("A", jit);
    let (b, _) = w.movie("B", jit);
    let (c, _) = w.movie("C", keep);

    w.lifecycle.request_title(ana, false, a).unwrap();
    assert!(matches!(w.lifecycle.request_title(ana, false, b), Err(LifecycleError::LimitReached(_))));
    // Keep libraries do not count, and an admin has no limit.
    w.lifecycle.request_title(ana, false, c).unwrap();
    w.lifecycle.request_title(admin, true, a).unwrap();
    w.lifecycle.request_title(admin, true, b).unwrap();
}

#[test]
fn cancelling_only_stops_the_search_when_nobody_else_is_waiting() {
    let w = world(false);
    let (ana, ben) = (w.user("ana", "user"), w.user("ben", "user"));
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Stalker", library);
    let first = w.lifecycle.request_title(ana, false, title).unwrap();
    let second = w.lifecycle.request_title(ben, false, title).unwrap();
    assert_eq!(w.lifecycle.owner_of(item).unwrap(), Some((first.id, ana)));

    // Ben cannot cancel Ana's request.
    assert!(matches!(w.lifecycle.cancel_request(ben, false, first.id), Err(LifecycleError::NotFound(_))));

    w.lifecycle.cancel_request(ana, false, first.id).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Wanted, "Ben still wants it");
    assert_eq!(w.lifecycle.owner_of(item).unwrap(), Some((second.id, ben)));

    w.lifecycle.cancel_request(ben, false, second.id).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::NotOnDisk);
    assert!(w.lifecycle.requests(None).unwrap().is_empty());
}

#[test]
fn a_move_the_rules_do_not_allow_is_refused() {
    let w = world(false);
    let library = w.library("Films", "keep");
    let (_, item) = w.movie("Solaris", library);
    assert!(matches!(
        w.lifecycle.transition(item, ItemState::Watched, None),
        Err(LifecycleError::BadTransition { from: "not_on_disk", to: "watched" })
    ));
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::NotOnDisk);
}

#[test]
fn keep_ahead_follows_the_requester_through_a_series() {
    let w = world(true);
    let (ana, ben) = (w.user("ana", "user"), w.user("ben", "user"));
    let library = w.series_library("Shows", "jit");
    let (title, e) = w.series("Dark", library, 5, "Ended");
    w.settings.set("jit.keep_ahead", json!(2)).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();

    // A request wants the first two episodes, not the special and not the rest.
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(w.states(&e), ["wanted", "wanted", "not_on_disk", "not_on_disk", "not_on_disk"]);
    assert_eq!(w.queued("search_item"), 2);

    for (n, item) in e.iter().take(2).enumerate() {
        w.import(*item, "Shows", library, &format!("Dark/Season 01/Dark - S01E0{}.mkv", n + 1));
    }
    // Someone else watching moves nothing.
    w.lifecycle.record_watched(ben, e[0], now(), None).unwrap();
    assert_eq!(w.states(&e), ["on_disk", "on_disk", "not_on_disk", "not_on_disk", "not_on_disk"]);

    // The requester watches episode 1: it waits for deletion and episode 3 is fetched at once.
    w.lifecycle.record_watched(ana, e[0], now(), None).unwrap();
    assert_eq!(w.states(&e), ["watched", "on_disk", "wanted", "not_on_disk", "not_on_disk"]);
    let report = w.lifecycle.sweep().unwrap();
    assert_eq!(report.deleted_files, 1);
    assert_eq!(w.states(&e)[0], "deleted");
    assert_eq!(w.lifecycle.request(request.id).unwrap().state, "active", "a series request stays open");
    assert!(w.data_dir.join("libraries/Shows/Dark/Season 01/Dark - S01E02.mkv").exists());

    // Raising keep-ahead for this request fetches more straight away.
    w.lifecycle.set_keep_ahead(ana, false, request.id, Some(4)).unwrap();
    assert_eq!(w.states(&e), ["deleted", "on_disk", "wanted", "wanted", "wanted"]);
    assert!(matches!(w.lifecycle.set_keep_ahead(ben, false, request.id, Some(3)), Err(LifecycleError::NotFound(_))));
    assert!(matches!(w.lifecycle.set_keep_ahead(ana, false, request.id, Some(0)), Err(LifecycleError::Invalid(_))));

    // Watching to the end of an ended series closes the request. The 2099 episode was never wanted.
    for (n, item) in e.iter().enumerate().skip(2) {
        w.import(*item, "Shows", library, &format!("Dark/Season 01/Dark - S01E0{}.mkv", n + 1));
    }
    for item in &e[1..] {
        w.lifecycle.record_watched(ana, *item, now(), None).unwrap();
    }
    w.lifecycle.sweep().unwrap();
    assert_eq!(w.states(&e), ["deleted"; 5]);
    assert_eq!(w.lifecycle.request(request.id).unwrap().state, "done");
    let unaired: String =
        w.db.read()
            .unwrap()
            .query_row("SELECT state FROM item WHERE air_date = '2099-01-01'", [], |r| r.get(0))
            .unwrap();
    assert_eq!(unaired, "not_on_disk");
    assert!(!w.data_dir.join("libraries/Shows/Dark").exists(), "empty season and series folders are removed");
}

#[test]
fn a_series_in_a_keep_library_wants_every_aired_episode_and_new_ones_as_they_air() {
    let w = world(false);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "keep");
    let (title, e) = w.series("Severance", library, 3, "Returning Series");
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(w.states(&e), ["wanted"; 3]);
    assert_eq!(request.item_ids.len(), 3);

    // The episode dated 2099 airs (its date is moved to the past): the next sweep wants it.
    w.db.write().execute("UPDATE item SET air_date = '2020-02-02' WHERE air_date = '2099-01-01'", []).unwrap();
    assert_eq!(w.lifecycle.sweep().unwrap().newly_wanted, 1);
    assert_eq!(w.lifecycle.request(request.id).unwrap().item_ids.len(), 4);
    assert_eq!(w.lifecycle.sweep().unwrap().newly_wanted, 0);

    // Cancelling stops every search that nobody else wants.
    w.lifecycle.cancel_request(ana, false, request.id).unwrap();
    assert_eq!(w.states(&e), ["not_on_disk"; 3]);
}

#[test]
fn a_caught_up_request_on_a_running_series_stays_open_for_the_next_episode() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "jit");
    let (title, e) = w.series("Andor", library, 1, "Returning Series");
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    w.import(e[0], "Shows", library, "Andor/Season 01/Andor - S01E01.mkv");
    w.lifecycle.record_watched(ana, e[0], now(), None).unwrap();
    assert_eq!(w.lifecycle.request(request.id).unwrap().state, "active");

    w.db.write().execute("UPDATE item SET air_date = '2020-02-02' WHERE air_date = '2099-01-01'", []).unwrap();
    assert_eq!(w.lifecycle.top_up_all(Some(title)).unwrap(), 1);
}

#[test]
fn over_the_space_limit_watched_files_go_first_then_files_nobody_asks_for() {
    let w = world(true);
    w.settings.set("storage.budget_gb", json!(1)).unwrap();
    let ana = w.user("ana", "user");
    let jit = w.library("Movies", "jit");
    let keep = w.library("Kept", "keep");

    let requested = |name: &str, library: i64, folder: &str| {
        let (title, item) = w.movie(name, library);
        let request = w.lifecycle.request_title(ana, false, title).unwrap();
        let path = w.import(item, folder, library, &format!("{name}.mkv"));
        (item, request.id, path)
    };
    let (watched, _, watched_path) = requested("Watched", jit, "Movies");
    let (dropped, dropped_request, dropped_path) = requested("Dropped", jit, "Movies");
    let (waiting, _, waiting_path) = requested("Waiting", jit, "Movies");
    let (kept, kept_request, kept_path) = requested("Kept one", keep, "Kept");
    // A file that was in the folder before AlphaReign: no request ever named it.
    let (_, found) = w.movie("Found", jit);
    let found_path = w.data_dir.join("libraries/Movies/Found.mkv");
    std::fs::write(&found_path, b"x").unwrap();
    w.db.write()
        .execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (?1, ?2, 'Found.mkv', 1, ?3)",
            params![found, jit, now()],
        )
        .unwrap();
    w.lifecycle.transition(found, ItemState::OnDisk, None).unwrap();

    w.lifecycle.record_watched(ana, watched, now(), None).unwrap();
    w.lifecycle.cancel_request(ana, false, dropped_request).unwrap();
    w.lifecycle.cancel_request(ana, false, kept_request).unwrap();
    // Each file counts as 600 MB: 3000 MB in all against a limit of 1024 MB.
    w.db.write().execute("UPDATE media_file SET size_bytes = 600 * 1024 * 1024", []).unwrap();
    assert!(w.lifecycle.space_needed().unwrap() > 1900 * 1024 * 1024);

    let report = w.lifecycle.sweep().unwrap();
    assert_eq!(report.deleted_files, 2);
    assert_eq!(report.freed_for_space, 1200 * 1024 * 1024);
    // The watched file and the one whose request ended are gone.
    assert!(!watched_path.exists() && !dropped_path.exists());
    assert_eq!(w.states(&[watched, dropped]), ["deleted", "deleted"]);
    // What someone waits to watch, what was there before AlphaReign, and the keep library stay,
    // although the libraries are still over the limit.
    assert!(waiting_path.exists() && found_path.exists() && kept_path.exists());
    assert_eq!(w.states(&[waiting, found, kept]), ["on_disk", "on_disk", "on_disk"]);
    assert!(w.lifecycle.space_needed().unwrap() > 0);

    // With no limit nothing more is asked for.
    w.settings.set("storage.budget_gb", json!(0)).unwrap();
    assert_eq!(w.lifecycle.space_needed().unwrap(), 0);
}

#[test]
fn an_admin_removes_a_bad_file_and_has_it_searched_for_again() {
    let w = world(true);
    let admin = w.user("ana", "admin");
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Alien", library);
    w.lifecycle.request_title(admin, true, title).unwrap();
    let file = w.import(item, "Films", library, "Alien (1979)/Alien.mkv");
    // The file came from this release.
    w.db.write()
        .execute("UPDATE media_file SET release_name = 'Alien.1979.CAM-BAD' WHERE item_id = ?1", [item])
        .unwrap();
    w.db.write()
        .execute(
            "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, grabbed_at)
             VALUES (?1, 'usenet', 'Alien.1979.CAM-BAD', 'bad-guid', 'http://x', ?2, ?2)",
            params![item, now()],
        )
        .unwrap();
    let searches = w.queued("search_item");

    // Nothing to delete is said plainly.
    let (_, other) = w.movie("Aliens", library);
    assert!(w.lifecycle.remove_file(other, admin, false, false).is_err());

    w.lifecycle.remove_file(item, admin, true, true).unwrap();
    assert!(!file.exists());
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Wanted);
    assert_eq!(w.queued("search_item"), searches + 1);
    let blocked: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT count(*) FROM blocklist WHERE guid = 'bad-guid'", [], |r| r.get(0))
            .unwrap();
    assert_eq!(blocked, 1);
    // The request stays open: the movie is still asked for.
    assert_eq!(w.lifecycle.requests(Some(admin)).unwrap().len(), 1);

    // Without a new search the item is simply without a file.
    let file = w.import(item, "Films", library, "Alien (1979)/Alien.mkv");
    w.lifecycle.remove_file(item, admin, false, false).unwrap();
    assert!(!file.exists());
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Deleted);
}

#[test]
fn a_library_that_works_a_season_at_a_time() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "jit");
    w.catalog.set_by_season(library, true).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    // Two seasons, all aired: four episodes and three.
    let (title, s1, s2) = {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, status, added_at) VALUES ('series', ?1, 'Dark', 'dark', 'Ended', ?2)",
            params![library, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        let add = |season: i64, episode: i64| {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, air_date, state_changed_at)
                 VALUES (?1, 'episode', ?2, ?3, '2020-01-01', ?4)",
                params![title, season, episode, now()],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let s1: Vec<i64> = (1..=4).map(|e| add(1, e)).collect();
        let s2: Vec<i64> = (1..=3).map(|e| add(2, e)).collect();
        (title, s1, s2)
    };

    // The request wants the whole first season and nothing of the second.
    w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(w.states(&s1), ["wanted"; 4]);
    assert_eq!(w.states(&s2), ["not_on_disk"; 3]);
    for (n, item) in s1.iter().enumerate() {
        w.import(*item, "Shows", library, &format!("Dark/Season 01/Dark - S01E0{}.mkv", n + 1));
    }

    // Watched episodes stay on disk while the season is not finished.
    w.lifecycle.record_watched(ana, s1[0], now(), None).unwrap();
    assert_eq!(w.lifecycle.sweep().unwrap().deleted_files, 0);
    assert_eq!(w.states(&s1), ["watched", "on_disk", "on_disk", "on_disk"]);
    assert_eq!(w.states(&s2), ["not_on_disk"; 3], "three episodes are left, so the next season waits");

    // With two episodes left, the next season is fetched.
    w.lifecycle.record_watched(ana, s1[1], now(), None).unwrap();
    assert_eq!(w.states(&s2), ["wanted"; 3]);
    assert_eq!(w.lifecycle.sweep().unwrap().deleted_files, 0);

    // The last episode of the season watched: the whole season goes.
    w.lifecycle.record_watched(ana, s1[2], now(), None).unwrap();
    w.lifecycle.record_watched(ana, s1[3], now(), None).unwrap();
    assert_eq!(w.lifecycle.sweep().unwrap().deleted_files, 4);
    assert_eq!(w.states(&s1), ["deleted"; 4]);
    assert_eq!(w.states(&s2), ["wanted"; 3]);
}

#[test]
fn a_file_with_two_episodes_stays_until_both_are_done_with_it() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "jit");
    let (title, e) = w.series("Dark", library, 2, "Ended");
    w.settings.set("jit.keep_ahead", json!(2)).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    w.lifecycle.request_title(ana, false, title).unwrap();
    // One file holds both episodes.
    let shared = "Dark/Season 01/Dark - S01E01-E02.mkv";
    let file = w.import(e[0], "Shows", library, shared);
    w.import(e[1], "Shows", library, shared);

    w.lifecycle.record_watched(ana, e[0], now(), None).unwrap();
    w.lifecycle.sweep().unwrap();
    assert_eq!(w.states(&e), ["deleted", "on_disk"]);
    assert!(file.exists(), "the second episode still needs the file");

    w.lifecycle.record_watched(ana, e[1], now(), None).unwrap();
    w.lifecycle.sweep().unwrap();
    assert_eq!(w.states(&e), ["deleted", "deleted"]);
    assert!(!file.exists());
}

#[test]
fn a_household_request_can_wait_for_an_admin() {
    let w = world(true);
    let (admin, ben) = (w.user("ana", "admin"), w.user("ben", "user"));
    let library = w.library("Films", "keep");
    let (heat, heat_item) = w.movie("Heat", library);
    let (alien, alien_item) = w.movie("Alien", library);
    w.settings.set("requests.need_approval", json!(true)).unwrap();

    // The admin's own request starts at once; the user's waits and searches for nothing.
    assert_eq!(w.lifecycle.request_title(admin, true, heat).unwrap().state, "active");
    let waiting = w.lifecycle.request_title(ben, false, alien).unwrap();
    assert_eq!(waiting.state, "pending");
    assert_eq!(w.lifecycle.item_state(alien_item).unwrap(), ItemState::NotOnDisk);
    assert_eq!(w.lifecycle.item_state(heat_item).unwrap(), ItemState::Wanted);
    // Asking again gives the same waiting request.
    assert_eq!(w.lifecycle.request_title(ben, false, alien).unwrap().id, waiting.id);
    assert_eq!(w.lifecycle.pending_requests(None).unwrap().len(), 1);
    assert!(w.lifecycle.pending_requests(Some(admin)).unwrap().is_empty());

    // Allowed, it becomes a request like any other.
    assert_eq!(w.lifecycle.approve_request(waiting.id, admin).unwrap().state, "active");
    assert_eq!(w.lifecycle.item_state(alien_item).unwrap(), ItemState::Wanted);
    assert!(w.lifecycle.approve_request(waiting.id, admin).is_err());

    // Turned down, nothing is searched for.
    let again = w.lifecycle.request_title(ben, false, heat).unwrap();
    w.lifecycle.decline_request(again.id, admin).unwrap();
    assert!(w.lifecycle.pending_requests(None).unwrap().is_empty());
    assert_eq!(w.lifecycle.requests(Some(ben)).unwrap().len(), 1);
}

#[test]
fn a_file_deleted_outside_ata_is_noticed_but_a_missing_disk_is_not() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Films", "keep");
    let (alien, alien_item) = w.movie("Alien", library);
    let (heat, heat_item) = w.movie("Heat", library);
    w.lifecycle.request_title(ana, false, alien).unwrap();
    w.lifecycle.request_title(ana, false, heat).unwrap();
    let alien_file = w.import(alien_item, "Films", library, "Alien (1979)/Alien.mkv");
    let heat_file = w.import(heat_item, "Films", library, "Heat (1995)/Heat.mkv");

    // Nothing is gone: nothing changes.
    assert_eq!(w.lifecycle.forget_vanished_files().unwrap().gone, 0);

    std::fs::remove_file(&alien_file).unwrap();
    let report = w.lifecycle.forget_vanished_files().unwrap();
    assert_eq!((report.gone, report.skipped_libraries.len()), (1, 0));
    assert_eq!(w.lifecycle.item_state(alien_item).unwrap(), ItemState::Deleted);
    assert_eq!(w.lifecycle.item_state(heat_item).unwrap(), ItemState::OnDisk);
    assert!(w.catalog.title(alien).unwrap().files.iter().all(|f| f.deleted_at.is_some()));

    // The whole library folder is away, as with a disk that is not connected: Heat stays on disk.
    std::fs::remove_dir_all(heat_file.parent().unwrap().parent().unwrap()).unwrap();
    let report = w.lifecycle.forget_vanished_files().unwrap();
    assert_eq!((report.gone, report.skipped_libraries), (0, vec!["Films".to_string()]));
    assert_eq!(w.lifecycle.item_state(heat_item).unwrap(), ItemState::OnDisk);
}

#[test]
fn the_requester_is_told_and_a_reported_problem_has_the_file_replaced() {
    let w = world(true);
    let (admin, ana) = (w.user("admin", "admin"), w.user("ana", "user"));
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Alien", library);
    w.settings.set("requests.need_approval", json!(true)).unwrap();
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(request.state, "pending");
    w.lifecycle.approve_request(request.id, admin).unwrap();
    let file = w.import(item, "Films", library, "Alien (1979)/Alien.mkv");
    // The import step records this; the requester is told that the movie is there.
    w.lifecycle.record("imported", Some(title), Some(item), None, "Imported Alien").unwrap();
    let (notices, unread) = w.lifecycle.notices(ana).unwrap();
    let kinds: Vec<&str> = notices.iter().map(|n| n.kind.as_str()).collect();
    assert_eq!((kinds, unread), (vec!["ready", "approved"], 2));
    w.lifecycle.read_notices(ana).unwrap();
    assert_eq!(w.lifecycle.notices(ana).unwrap().1, 0);
    assert!(w.lifecycle.notices(admin).unwrap().0.is_empty());

    // Ana says the sound is wrong. The admin sees it and has the file replaced.
    let problem = w.lifecycle.report_problem(ana, item, "audio", "no sound after the first hour").unwrap();
    assert!(w.lifecycle.report_problem(ana, item, "audio", "").is_err(), "one open report for a file is enough");
    assert_eq!(w.lifecycle.problems(None, true).unwrap().len(), 1);
    let resolved = w.lifecycle.resolve_problem(problem.id, admin, "replace").unwrap();
    assert_eq!(resolved.state, "resolved");
    // Nothing is deleted: the file stays until another one is in its place.
    assert!(resolved.resolution.unwrap().ends_with("The file stays until the new one is here"));
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    assert!(file.is_file() && w.lifecycle.is_reported(item).unwrap());
    assert!(w.lifecycle.problems(None, true).unwrap().is_empty());
    let (notices, unread) = w.lifecycle.notices(ana).unwrap();
    assert_eq!((notices[0].kind.as_str(), unread), ("problem", 1));
}

#[test]
fn a_series_request_can_ask_for_only_new_episodes_or_the_specials() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.catalog.create_library("Series", "series", "keep", 1).unwrap().id;
    // Four aired episodes, one that airs in 2099 and one special.
    let (title, aired) = w.series("Severance", library, 4, "Returning Series");
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(w.lifecycle.request(request.id).unwrap().item_ids.len(), 4);

    // Only new episodes: the four that aired stop being searched for.
    let only_new = ar_lifecycle::RequestScope { only_new: true, ..Default::default() };
    let narrowed = w.lifecycle.set_scope(ana, false, request.id, &only_new).unwrap();
    assert!(narrowed.item_ids.is_empty() && narrowed.from_date.is_some());
    for item in &aired {
        assert_eq!(w.lifecycle.item_state(*item).unwrap(), ItemState::NotOnDisk);
    }

    // Everything again, with the specials: the four episodes and the special are wanted.
    let all = ar_lifecycle::RequestScope { specials: true, ..Default::default() };
    assert_eq!(w.lifecycle.set_scope(ana, false, request.id, &all).unwrap().item_ids.len(), 5);

    // One season that does not exist asks for nothing but the specials.
    let other = ar_lifecycle::RequestScope { seasons: Some(vec![7]), specials: true, ..Default::default() };
    assert_eq!(w.lifecycle.set_scope(ana, false, request.id, &other).unwrap().item_ids.len(), 1);
    assert!(
        w.lifecycle
            .set_scope(
                ana,
                false,
                request.id,
                &ar_lifecycle::RequestScope { seasons: Some(vec![]), ..Default::default() }
            )
            .is_err()
    );
}

#[test]
fn a_file_the_scan_did_not_recognise_is_tied_to_a_title_by_hand() {
    let w = world(true);
    let admin = w.user("admin", "admin");
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Alien", library);
    let folder = w.data_dir.join("libraries/Films/odd name");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a1.mkv"), vec![0u8; 4096]).unwrap();

    // A file outside the library folder, or one that is not there, is refused.
    assert!(w.lifecycle.adopt_file(library, "../../alphareign.db", item, admin).is_err());
    assert!(w.lifecycle.adopt_file(library, "odd name/none.mkv", item, admin).is_err());

    w.lifecycle.adopt_file(library, "odd name/a1.mkv", item, admin).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    let files = w.catalog.title(title).unwrap().files;
    assert_eq!((files.len(), files[0].path.as_str(), files[0].size_bytes), (1, "odd name/a1.mkv", 4096));
    // The same file, or a second file for the movie, is refused.
    assert!(w.lifecycle.adopt_file(library, "odd name/a1.mkv", item, admin).is_err());
}

#[test]
fn a_movie_that_is_not_out_yet_waits_for_its_day() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Dune: Part Three", library);
    w.db.write().execute("UPDATE item SET air_date = '2099-12-18' WHERE id = ?1", [item]).unwrap();
    w.lifecycle.request_title(ana, false, title).unwrap();
    // Requested, but nothing is searched for yet.
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::NotOnDisk);
    assert_eq!(w.lifecycle.sweep().unwrap().newly_wanted, 0);

    // The day has come: the next look makes it wanted.
    w.db.write().execute("UPDATE item SET air_date = '2020-01-01' WHERE id = ?1", [item]).unwrap();
    assert_eq!(w.lifecycle.sweep().unwrap().newly_wanted, 1);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Wanted);
}

#[test]
fn a_followed_artist_has_new_albums_requested_and_old_ones_left_alone() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.catalog.create_library("Music", "music", "keep", 1).unwrap().id;
    let (artist, old_album) = {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, added_at) VALUES ('artist', ?1, 'Daft Punk', 'daft punk', ?2)",
            params![library, now()],
        )
        .unwrap();
        let artist = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO item (title_id, kind, name, air_date, external_id, state_changed_at)
             VALUES (?1, 'album', 'Discovery', '2001-03-12', 'rg-1', ?2)",
            params![artist, now()],
        )
        .unwrap();
        (artist, conn.last_insert_rowid())
    };
    // Nobody follows: nothing is asked for.
    assert_eq!(w.lifecycle.request_new_albums(artist).unwrap(), 0);
    w.lifecycle.set_follow(ana, artist, true).unwrap();
    assert_eq!(w.lifecycle.follower(artist).unwrap().map(|(id, _)| id), Some(ana));
    // The album from before stays as it is.
    assert_eq!(w.lifecycle.request_new_albums(artist).unwrap(), 0);

    // A new album comes out today: it is requested for ana, once.
    let new_album = {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO item (title_id, kind, name, air_date, external_id, state_changed_at)
             VALUES (?1, 'album', 'New One', date('now'), 'rg-2', ?2)",
            params![artist, now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    assert_eq!(w.lifecycle.request_new_albums(artist).unwrap(), 1);
    assert_eq!(w.lifecycle.item_state(new_album).unwrap(), ItemState::Wanted);
    assert_eq!(w.lifecycle.item_state(old_album).unwrap(), ItemState::NotOnDisk);
    assert_eq!(w.lifecycle.request_new_albums(artist).unwrap(), 0);
}

#[test]
fn the_regular_look_does_not_search_again_for_what_was_not_found() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.catalog.create_library("Series", "series", "keep", 1).unwrap().id;
    let (title, aired) = w.series("Severance", library, 2, "Returning Series");
    w.lifecycle.request_title(ana, false, title).unwrap();
    // The search found nothing for the first episode.
    w.lifecycle.transition(aired[0], ItemState::Unavailable, None).unwrap();
    let searches = || w.jobs.list(100).unwrap().iter().filter(|j| j.kind == "search_item").count();
    let before = searches();
    // The look every few minutes leaves it: it has its own times to be tried again.
    assert_eq!(w.lifecycle.sweep().unwrap().newly_wanted, 0);
    assert_eq!(w.lifecycle.item_state(aired[0]).unwrap(), ItemState::Unavailable);
    assert_eq!(searches(), before);
}

#[test]
fn episodes_marked_as_watched_are_not_fetched() {
    // A Keep library: every aired episode is owed, except the ones the person has seen already.
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.catalog.create_library("Series", "series", "keep", 1).unwrap().id;
    let (title, aired) = w.series("Severance", library, 4, "Returning Series");
    // Seen the first two somewhere else, before asking.
    assert_eq!(w.lifecycle.mark_watched_many(ana, title, &aired[..2], true).unwrap(), 2);
    assert_eq!(w.lifecycle.watched_items(ana, title).unwrap(), aired[..2].to_vec());
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(w.lifecycle.request(request.id).unwrap().item_ids, aired[2..].to_vec());
    assert_eq!(w.lifecycle.item_state(aired[0]).unwrap(), ItemState::NotOnDisk);
    assert_eq!(w.lifecycle.item_state(aired[2]).unwrap(), ItemState::Wanted);

    // Marking the third after asking stops the search for it.
    w.lifecycle.mark_watched_many(ana, title, &aired[2..3], true).unwrap();
    assert_eq!(w.lifecycle.item_state(aired[2]).unwrap(), ItemState::NotOnDisk);
    assert_eq!(w.lifecycle.request(request.id).unwrap().item_ids, aired[3..].to_vec());

    // Taking the mark back asks for it again.
    assert_eq!(w.lifecycle.mark_watched_many(ana, title, &aired[2..3], false).unwrap(), 1);
    assert_eq!(w.lifecycle.item_state(aired[2]).unwrap(), ItemState::Wanted);
}

#[test]
fn in_a_just_in_time_library_marking_moves_the_place_to_start_from() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.catalog.create_library("Series", "series", "jit", 1).unwrap().id;
    let (title, aired) = w.series("Severance", library, 8, "Returning Series");
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    let ahead = w.lifecycle.request(request.id).unwrap().item_ids.len();
    assert!((1..8).contains(&ahead));
    // The first five are seen: what is fetched now starts at the sixth.
    w.lifecycle.mark_watched_many(ana, title, &aired[..5], true).unwrap();
    let owed = w.lifecycle.request(request.id).unwrap().item_ids;
    assert_eq!(owed.first(), Some(&aired[5]));
    for early in &aired[..5] {
        assert_eq!(w.lifecycle.item_state(*early).unwrap(), ItemState::NotOnDisk);
    }
    assert_eq!(w.lifecycle.item_state(aired[5]).unwrap(), ItemState::Wanted);
}

#[test]
fn switching_a_series_to_keep_asks_for_every_episode_not_watched() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.catalog.create_library("Series", "series", "jit", 1).unwrap().id;
    let (title, aired) = w.series("Severance", library, 8, "Returning Series");
    w.lifecycle.mark_watched_many(ana, title, &aired[..3], true).unwrap();
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    // Just-in-time: a few episodes ahead, from the fourth on.
    let ahead = w.lifecycle.request(request.id).unwrap().item_ids;
    assert!(ahead.len() < 5 && ahead.first() == Some(&aired[3]));

    // This one series is kept from now on: the rest of what was not watched is asked for at once.
    w.catalog.set_title_retention(title, Some("keep")).unwrap();
    w.lifecycle.top_up_all(Some(title)).unwrap();
    assert_eq!(w.lifecycle.request(request.id).unwrap().item_ids, aired[3..].to_vec());
    for episode in &aired[3..] {
        assert_eq!(w.lifecycle.item_state(*episode).unwrap(), ItemState::Wanted);
    }
    // The three that were watched and have no file are left alone.
    assert_eq!(w.lifecycle.item_state(aired[0]).unwrap(), ItemState::NotOnDisk);
}

#[test]
fn a_movie_moves_to_another_movie_library_with_its_whole_folder() {
    let w = world(false);
    let admin = w.user("admin", "admin");
    let movies = w.library("Movies", "keep");
    let kids = w.library("Kids Movies", "keep");
    let (title, item) = w.movie("Bluey", movies);
    w.lifecycle.transition(item, ItemState::Wanted, None).unwrap();
    let old = w.import(item, "Movies", movies, "Bluey (2024)/Bluey (2024).mkv");
    // What sits beside the video goes with it: a subtitle and a file AlphaReign does not know.
    std::fs::write(old.with_file_name("Bluey (2024).en.srt"), "1").unwrap();
    std::fs::write(old.with_file_name("poster.jpg"), "1").unwrap();

    assert_eq!(w.importer().move_title(title, kids, admin).unwrap(), 1);

    let new_folder = w.data_dir.join("libraries").join("Kids Movies").join("Bluey (2024)");
    for name in ["Bluey (2024).mkv", "Bluey (2024).en.srt", "poster.jpg"] {
        assert!(new_folder.join(name).is_file(), "{name}");
    }
    assert!(!old.parent().unwrap().exists());
    assert_eq!(w.catalog.title(title).unwrap().library_id, Some(kids));
    let file_library: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT library_id FROM media_file WHERE item_id = ?1", [item], |r| r.get(0))
            .unwrap();
    assert_eq!(file_library, kids);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    // The media servers are told about both folders, and the move is in the history.
    assert_eq!(w.queued("library_changed"), 2);
    assert!(w.lifecycle.history(10).unwrap().iter().any(|h| h.message == "Moved Bluey from Movies to Kids Movies"));
    // The library the title left is empty and can be removed.
    w.catalog.delete_library(movies).unwrap();
}

#[test]
fn a_move_is_refused_for_another_kind_and_for_a_file_in_the_way() {
    let w = world(false);
    let admin = w.user("admin", "admin");
    let movies = w.library("Movies", "keep");
    let kids = w.library("Kids Movies", "keep");
    let series = w.series_library("Series", "keep");
    let (title, item) = w.movie("Bluey", movies);
    w.lifecycle.transition(item, ItemState::Wanted, None).unwrap();
    let old = w.import(item, "Movies", movies, "Bluey (2024)/Bluey (2024).mkv");

    assert!(matches!(w.importer().move_title(title, series, admin), Err(LifecycleError::Invalid(_))));
    assert!(matches!(w.importer().move_title(title, movies, admin), Err(LifecycleError::Invalid(_))));

    // The new library has the same file already: nothing moves and nothing changes.
    let taken = w.data_dir.join("libraries").join("Kids Movies").join("Bluey (2024)").join("Bluey (2024).mkv");
    std::fs::create_dir_all(taken.parent().unwrap()).unwrap();
    std::fs::write(&taken, "other").unwrap();
    let refused = w.importer().move_title(title, kids, admin).unwrap_err();
    assert!(refused.to_string().contains("already has a file"), "{refused}");
    assert!(old.is_file());
    assert_eq!(std::fs::read(&taken).unwrap(), b"other");
    assert_eq!(w.catalog.title(title).unwrap().library_id, Some(movies));
}

#[test]
fn a_series_moves_to_an_anime_library_and_leaves_the_files_of_others() {
    let w = world(false);
    let admin = w.user("admin", "admin");
    let series = w.series_library("Series", "keep");
    let anime = w.catalog.create_library("Anime", "anime", "keep", 1).unwrap().id;
    let (frieren, episodes) = w.series("Frieren", series, 2, "Ended");
    let (other, other_episodes) = w.series("Severance", series, 1, "Ended");
    w.lifecycle.transition(episodes[0], ItemState::Wanted, None).unwrap();
    let first = w.import(episodes[0], "Series", series, "Frieren/Season 01/Frieren - S01E01.mkv");
    w.lifecycle.transition(episodes[1], ItemState::Wanted, None).unwrap();
    let second = w.import(episodes[1], "Series", series, "Frieren/Season 01/Frieren - S01E02.mkv");
    w.lifecycle.transition(other_episodes[0], ItemState::Wanted, None).unwrap();
    let stays = w.import(other_episodes[0], "Series", series, "Severance/Season 01/Severance - S01E01.mkv");

    assert_eq!(w.importer().move_title(frieren, anime, admin).unwrap(), 1);

    let season = w.data_dir.join("libraries").join("Anime").join("Frieren").join("Season 01");
    assert!(season.join("Frieren - S01E01.mkv").is_file() && season.join("Frieren - S01E02.mkv").is_file());
    assert!(!first.exists() && !second.exists());
    assert!(stays.is_file());
    assert_eq!(w.catalog.title(other).unwrap().library_id, Some(series));
    assert_eq!(w.catalog.title(frieren).unwrap().library_id, Some(anime));
}

#[test]
fn moving_to_a_library_that_keeps_its_files_asks_for_the_rest() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let admin = w.user("admin", "admin");
    let jit = w.series_library("Series", "jit");
    let keep = w.series_library("Kids Series", "keep");
    let (title, aired) = w.series("Bluey", jit, 8, "Returning Series");
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    assert!(w.lifecycle.request(request.id).unwrap().item_ids.len() < 8);

    w.importer().move_title(title, keep, admin).unwrap();
    assert_eq!(w.lifecycle.request(request.id).unwrap().item_ids, aired);
}

#[test]
fn a_request_made_with_a_scope_never_wants_what_is_outside_it() {
    let w = world(false);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "keep");
    let (title, episodes) = w.series("Severance", library, 3, "Returning Series");
    // Season 7 does not exist: nothing aired is asked for, and nothing becomes wanted on the way.
    let scope = ar_lifecycle::RequestScope { seasons: Some(vec![7]), ..Default::default() };
    let request = w.lifecycle.request_title_scoped(ana, false, title, Some(&scope)).unwrap();
    assert_eq!(request.seasons, Some(vec![7]));
    assert!(request.item_ids.is_empty());
    assert_eq!(w.states(&episodes), ["not_on_disk"; 3]);
    // Asking again returns the open request with the scope it has.
    let all = w.lifecycle.request_title_scoped(ana, false, title, None).unwrap();
    assert_eq!((all.id, all.seasons), (request.id, Some(vec![7])));

    // Only new episodes, for another person.
    let ben = w.user("ben", "user");
    let only_new = ar_lifecycle::RequestScope { only_new: true, ..Default::default() };
    let later = w.lifecycle.request_title_scoped(ben, false, title, Some(&only_new)).unwrap();
    assert!(later.from_date.is_some() && later.item_ids.is_empty());
    assert_eq!(w.states(&episodes), ["not_on_disk"; 3]);
}

#[test]
fn the_requests_on_a_title_are_removed_at_once() {
    let w = world(false);
    let (ana, ben, boss) = (w.user("ana", "user"), w.user("ben", "user"), w.user("boss", "admin"));
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Stalker", library);
    w.lifecycle.request_title(ana, false, title).unwrap();
    w.lifecycle.request_title(ben, false, title).unwrap();

    // A user takes back only their own request: Ben still wants it.
    assert_eq!(w.lifecycle.cancel_title_requests(ana, false, title).unwrap(), 1);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Wanted);
    assert_eq!(w.lifecycle.cancel_title_requests(ana, false, title).unwrap(), 0);

    // An admin takes back every request; nothing is searched for any more.
    w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!(w.lifecycle.cancel_title_requests(boss, true, title).unwrap(), 2);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::NotOnDisk);
    assert!(w.lifecycle.requests(None).unwrap().is_empty());

    // A title nobody asked for is left as it is.
    let (other, other_item) = w.movie("Solaris", library);
    assert_eq!(w.lifecycle.cancel_title_requests(boss, true, other).unwrap(), 0);
    assert_eq!(w.lifecycle.item_state(other_item).unwrap(), ItemState::NotOnDisk);
}

/// A download of an item, as a grab makes it.
fn download_of(w: &World, item: i64, state: &str) -> i64 {
    let conn = w.db.write();
    conn.execute(
        "INSERT INTO download (item_id, protocol, name, state, created_at) VALUES (?1, 'torrent', 'Made.Up.Show.S01E01', ?2, ?3)",
        ar_db::rusqlite::params![item, state, ar_db::now()],
    )
    .unwrap();
    conn.last_insert_rowid()
}

#[test]
fn the_sweep_never_makes_an_episode_that_is_downloading_wanted_again() {
    let w = world(false);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "keep");
    let (title, episodes) = w.series("Made Up Show", library, 3, "Returning Series");
    w.lifecycle.request_title(ana, false, title).unwrap();
    // The first episode was grabbed: its download is on its way.
    w.lifecycle.transition(episodes[0], ItemState::Downloading, None).unwrap();
    download_of(&w, episodes[0], "queued");
    let searches = w.queued("search_item");

    // Two sweeps, as every five minutes.
    w.lifecycle.sweep().unwrap();
    w.lifecycle.sweep().unwrap();
    assert_eq!(w.lifecycle.item_state(episodes[0]).unwrap(), ItemState::Downloading);
    assert_eq!(w.queued("search_item"), searches, "no new search for any episode");
    let downloads: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT count(*) FROM download WHERE item_id = ?1", [episodes[0]], |r| r.get(0))
            .unwrap();
    assert_eq!(downloads, 1);
}

#[test]
fn a_cancel_stops_every_download_of_the_item_whatever_its_state_says() {
    let w = world(false);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "keep");
    let (title, episodes) = w.series("Made Up Show", library, 3, "Returning Series");
    let request = w.lifecycle.request_title(ana, false, title).unwrap();
    // A search that found nothing new called the first episode unavailable while its download waited.
    w.lifecycle.transition(episodes[0], ItemState::Unavailable, None).unwrap();
    download_of(&w, episodes[0], "queued");
    let cancels = w.queued("cancel_download");

    w.lifecycle.cancel_request(ana, false, request.id).unwrap();
    assert_eq!(w.queued("cancel_download"), cancels + 1, "its download is stopped");
    assert_eq!(w.lifecycle.item_state(episodes[0]).unwrap(), ItemState::NotOnDisk);
}

#[test]
fn a_search_a_person_asked_for_goes_before_the_ones_the_regular_look_starts() {
    let w = world(false);
    let ana = w.user("ana", "admin");
    let library = w.series_library("Series", "keep");
    let (title, items) = w.series("Made Up Show", library, 3, "Returning Series");
    w.lifecycle.request_title(ana, true, title).unwrap();
    let priorities = |w: &World| -> Vec<i64> {
        let mut found: Vec<i64> = w
            .jobs
            .list(100)
            .unwrap()
            .iter()
            .filter(|j| j.kind == ar_lifecycle::JOB_SEARCH_ITEM && j.state == "queued")
            .map(|j| j.priority)
            .collect();
        found.sort();
        found
    };
    assert_eq!(priorities(&w), [15, 15, 15], "the request's own searches");

    // An episode that is wanted again later is found by the regular look, which waits its turn.
    w.db.write().execute("UPDATE item SET state = 'not_on_disk' WHERE id = ?1", [items[0]]).unwrap();
    w.db.write().execute("DELETE FROM job", []).unwrap();
    w.lifecycle.top_up_all(None).unwrap();
    assert_eq!(priorities(&w), [10]);
}

#[test]
fn an_episode_left_downloading_with_nothing_on_its_way_is_searched_for_again() {
    let w = world(false);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "keep");
    let (title, episodes) = w.series("Made Up Show", library, 4, "Ended");
    w.lifecycle.request_title(ana, false, title).unwrap();
    let set = |item: i64, sql: &str, value: Option<i64>| {
        w.db.write().execute(sql, ar_db::rusqlite::params![value, item]).unwrap();
    };
    // Episode 1: its pack was imported long ago and did not bring it.
    let pack = download_of(&w, episodes[3], "imported");
    w.db.write().execute("UPDATE download SET finished_at = 1 WHERE id = ?1", [pack]).unwrap();
    // Episode 2: its pack is still downloading.
    let running = download_of(&w, episodes[3], "downloading");
    // Episode 3: a download of its own is queued.
    download_of(&w, episodes[2], "queued");
    for (item, waits) in [(episodes[0], Some(pack)), (episodes[1], Some(running)), (episodes[2], None)] {
        w.db.write().execute("UPDATE item SET state = 'downloading' WHERE id = ?1", [item]).unwrap();
        set(item, "UPDATE item SET pack_download_id = ?1 WHERE id = ?2", waits);
    }
    w.db.write().execute("DELETE FROM job", []).unwrap();

    let report = w.lifecycle.sweep().unwrap();
    assert_eq!(report.stranded, 1);
    assert_eq!(w.states(&episodes[..3]), ["wanted", "downloading", "downloading"]);
    let waits: Option<i64> =
        w.db.read()
            .unwrap()
            .query_row("SELECT pack_download_id FROM item WHERE id = ?1", [episodes[0]], |r| r.get(0))
            .unwrap();
    assert_eq!(waits, None);
    let searched: i64 = w
        .db
        .read()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM job WHERE kind = ?1 AND state = 'queued' AND json_extract(payload, '$.itemId') = ?2",
            ar_db::rusqlite::params![ar_lifecycle::JOB_SEARCH_ITEM, episodes[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(searched, 1);
}

#[test]
fn marking_watched_or_not_clears_the_resume_point() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.catalog.create_library("Series", "series", "keep", 1).unwrap().id;
    let (title, aired) = w.series("Severance", library, 4, "Returning Series");
    let stop = |item: i64, at: i64| {
        w.db.write()
            .execute(
                "INSERT OR REPLACE INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (?1, ?2, 300, 3000, ?3)",
                params![ana, item, at],
            )
            .unwrap();
    };
    let resume = |item: i64| -> bool {
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM play_position WHERE user_id = ?1 AND item_id = ?2",
                params![ana, item],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            > 0
    };
    let now = ar_db::now();
    // A season marked at once: none of its episodes keeps a resume point.
    stop(aired[0], now);
    stop(aired[1], now);
    w.lifecycle.mark_watched_many(ana, title, &aired[..2], true).unwrap();
    assert!(!resume(aired[0]) && !resume(aired[1]));
    // Marked not watched: from the start again.
    stop(aired[0], now);
    w.lifecycle.mark_watched_many(ana, title, &aired[..1], false).unwrap();
    assert!(!resume(aired[0]));
    // One item marked by hand (played now).
    stop(aired[2], now);
    w.lifecycle.record_watched(ana, aired[2], now + 1, None).unwrap();
    assert!(!resume(aired[2]));
    // A media server reporting an older viewing leaves a newer resume point alone.
    stop(aired[3], now);
    w.lifecycle.record_watched(ana, aired[3], now - 86_400, None).unwrap();
    assert!(resume(aired[3]));
}

#[test]
fn multi_user_jit_requests_wait_for_every_requester_and_close_all_when_done() {
    let w = world(true);
    let (ana, ben, cam) = (w.user("ana", "user"), w.user("ben", "user"), w.user("cam", "user"));
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Heat", library);

    let req_ana = w.lifecycle.request_title(ana, false, title).unwrap();
    let req_ben = w.lifecycle.request_title(ben, false, title).unwrap();
    let file = w.import(item, "Now", library, "Heat (1995)/Heat.mkv");

    // Ana watches: Ben still has an active request and has not watched yet, so it stays OnDisk.
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);

    // Ben watches too: every active requester has seen it, so it becomes Watched.
    w.lifecycle.record_watched(ben, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Watched);

    // Cam requests it before the delete delay expires: it reverts to OnDisk so Cam does not lose it.
    let req_cam = w.lifecycle.request_title(cam, false, title).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);

    // Cam cancels: Ana and Ben already watched, so it returns to Watched.
    w.lifecycle.cancel_request(cam, false, req_cam.id).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Watched);

    // While an active stream plays the item, sweep leaves the file alone even with 0h delay.
    let playing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let guarded = w.lifecycle.clone().with_active_check({
        let playing = playing.clone();
        std::sync::Arc::new(move |id| id == item && playing.load(std::sync::atomic::Ordering::SeqCst))
    });
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    assert_eq!(guarded.sweep().unwrap().deleted_files, 0);
    assert!(file.exists());

    // Stream ends: sweep deletes the file and closes both Ana's and Ben's requests.
    playing.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(guarded.sweep().unwrap().deleted_files, 1);
    assert!(!file.exists());
    assert_eq!(w.lifecycle.request(req_ana.id).unwrap().state, "done");
    assert_eq!(w.lifecycle.request(req_ben.id).unwrap().state, "done");
    assert_eq!(w.lifecycle.active_jit_titles(ana).unwrap(), 0);
    assert_eq!(w.lifecycle.active_jit_titles(ben).unwrap(), 0);
}

#[test]
fn re_requesting_a_finished_ended_series_fetches_it_again_and_specials_follow_regular_episodes() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "jit");
    let (title, e) = w.series("Dark", library, 3, "Ended");
    w.settings.set("jit.keep_ahead", json!(2)).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();

    // First run through the ended series.
    let first = w.lifecycle.request_title(ana, false, title).unwrap();
    for (n, item) in e.iter().enumerate() {
        w.import(*item, "Shows", library, &format!("Dark/Season 01/Dark - S01E0{}.mkv", n + 1));
        w.lifecycle.record_watched(ana, *item, now(), None).unwrap();
    }
    w.lifecycle.sweep().unwrap();
    assert_eq!(w.lifecycle.request(first.id).unwrap().state, "done");
    assert_eq!(w.states(&e), ["deleted"; 3]);

    // The first viewing was a while ago.
    w.db.write().execute("UPDATE watch_state SET played_at = played_at - 86400", []).unwrap();

    // Re-requesting with specials enabled starts fresh at S01E01 and S01E02 (not Season 0 and not 'done').
    let scope = ar_lifecycle::RequestScope { specials: true, ..Default::default() };
    let rewatch = w.lifecycle.request_title_scoped(ana, false, title, Some(&scope)).unwrap();
    assert_eq!(rewatch.state, "active");
    assert_eq!(w.states(&e), ["wanted", "wanted", "deleted"]);
    // The marks of the first viewing are kept.
    assert_eq!(w.lifecycle.watched_items(ana, title).unwrap().len(), 3);

    // Watching the first one again moves on to the third, and the request ends after the last.
    w.import(e[0], "Shows", library, "Dark/Season 01/Dark - S01E01.mkv");
    w.lifecycle.record_watched(ana, e[0], now(), None).unwrap();
    assert_eq!(w.states(&e), ["watched", "wanted", "wanted"]);
    for n in [1, 2] {
        w.import(e[n], "Shows", library, &format!("Dark/Season 01/Dark - S01E0{}.mkv", n + 1));
        // By hand this time: an old mark is brought up to date.
        w.lifecycle.mark_watched_many(ana, title, &[e[n]], true).unwrap();
    }
    assert_eq!(w.lifecycle.request(rewatch.id).unwrap().state, "active");
    let special = w.catalog.title(title).unwrap().items.iter().find(|i| i.season_number == Some(0)).unwrap().id;
    w.lifecycle.record_watched(ana, special, now(), None).unwrap();
    assert_eq!(w.lifecycle.request(rewatch.id).unwrap().state, "done");
}

#[test]
fn a_movie_asked_for_again_is_not_deleted_for_a_viewing_of_years_ago() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Heat", library);
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    let years_ago = now() - 3 * 365 * 86_400;

    // Seen years ago on the media server, which says so before the file arrives and after.
    w.lifecycle.request_title(ana, false, title).unwrap();
    w.lifecycle.record_watched(ana, item, years_ago, None).unwrap();
    let file = w.import(item, "Now", library, "Heat (1995)/Heat.mkv");
    w.lifecycle.record_watched(ana, item, years_ago, None).unwrap();
    w.lifecycle.sweep().unwrap();
    assert!(file.exists());
    // The old viewing is on record all the same.
    assert_eq!(w.lifecycle.watched_items(ana, title).unwrap(), [item]);

    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    w.lifecycle.sweep().unwrap();
    assert!(!file.exists());
}

#[test]
fn asking_for_a_watched_title_in_a_library_that_keeps_files_leaves_the_marks() {
    let w = world(true);
    let ana = w.user("ana", "admin");
    let (movies, shows) = (w.library("Kept", "keep"), w.series_library("Shows", "keep"));
    let (movie, item) = w.movie("Heat", movies);
    let (series, e) = w.series("Dark", shows, 3, "Ended");
    let before = now() - 86_400;
    for item in e.iter().chain([&item]) {
        w.lifecycle.record_watched(ana, *item, before, None).unwrap();
    }
    w.lifecycle.request_title(ana, true, movie).unwrap();
    w.lifecycle.request_title(ana, true, series).unwrap();
    assert_eq!(w.lifecycle.watched_items(ana, movie).unwrap().len(), 1);
    assert_eq!(w.lifecycle.watched_items(ana, series).unwrap().len(), 3);
    // They come back: that is what was asked.
    assert_eq!(w.states(&e), ["wanted"; 3]);
}

#[test]
fn a_person_far_behind_does_not_hold_the_files_of_one_far_ahead() {
    let w = world(true);
    let (ana, ben) = (w.user("ana", "user"), w.user("ben", "user"));
    let library = w.series_library("Shows", "jit");
    let (title, e) = w.series("Dark", library, 8, "Returning Series");
    w.settings.set("jit.keep_ahead", json!(2)).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    for item in &e[..5] {
        w.lifecycle.record_watched(ana, *item, now() - 60, None).unwrap();
    }
    w.lifecycle.request_title(ana, false, title).unwrap();
    w.lifecycle.request_title(ben, false, title).unwrap();
    let ahead = w.import(e[5], "Shows", library, "Dark/Season 01/Dark - S01E06.mkv");
    let first = w.import(e[0], "Shows", library, "Dark/Season 01/Dark - S01E01.mkv");
    w.lifecycle.record_watched(ana, e[5], now(), None).unwrap();
    w.lifecycle.sweep().unwrap();
    assert!(!ahead.exists(), "Ben is five episodes from it");
    assert!(first.exists(), "Ben is about to watch it");
}

#[cfg(unix)]
#[test]
fn a_library_folder_that_is_a_link_to_another_disk_is_not_taken_for_gone() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Heat", library);
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    let elsewhere = w.data_dir.join("other-disk/Heat (1995)");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(w.data_dir.join("libraries/Now")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, w.data_dir.join("libraries/Now/Heat (1995)")).unwrap();
    w.lifecycle.request_title(ana, false, title).unwrap();
    let file = w.import(item, "Now", library, "Heat (1995)/Heat.mkv");

    assert_eq!(w.lifecycle.forget_vanished_files().unwrap().gone, 0);
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    w.lifecycle.sweep().unwrap();
    assert!(!file.exists());
}

#[test]
fn some_episodes_can_be_requested_without_the_series() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "jit");
    let (title, e) = w.series("Dark", library, 6, "Ended");
    let (other, foreign) = w.series("Light", library, 1, "Ended");
    w.settings.set("jit.keep_ahead", json!(2)).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();

    let request = w.lifecycle.request_episodes(ana, false, title, &[e[3], foreign[0]]).unwrap();
    assert!(request.only_items);
    assert_eq!(request.item_ids, [e[3]], "an episode of another series is left out");
    let far = "not_on_disk";
    assert_eq!(w.states(&e), [far, far, far, "wanted", far, far]);
    assert!(matches!(w.lifecycle.request_episodes(ana, false, title, &foreign), Err(LifecycleError::Invalid(_))));

    // Another press goes on the same request, and the regular look adds nothing.
    let again = w.lifecycle.request_episodes(ana, false, title, &[e[5]]).unwrap();
    assert_eq!((again.id, again.item_ids), (request.id, vec![e[3], e[5]]));
    w.lifecycle.top_up_all(None).unwrap();
    assert_eq!(w.states(&e), [far, far, far, "wanted", far, "wanted"]);

    // One is watched: its file goes, the request goes on. Both watched: it is done.
    for item in [e[3], e[5]] {
        w.import(item, "Shows", library, &format!("Dark/Season 01/{item}.mkv"));
        assert_eq!(w.lifecycle.request(request.id).unwrap().state, "active");
        w.lifecycle.record_watched(ana, item, now(), None).unwrap();
        w.lifecycle.sweep().unwrap();
        assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Deleted);
    }
    assert_eq!(w.lifecycle.request(request.id).unwrap().state, "done");

    // To see one again: the mark of the first time does not count.
    w.db.write().execute("UPDATE watch_state SET played_at = played_at - 1000", []).unwrap();
    let second = w.lifecycle.request_episodes(ana, false, title, &[e[3]]).unwrap();
    assert_eq!(w.lifecycle.item_state(e[3]).unwrap(), ItemState::Wanted);

    // The whole series now: the same request made wider, with the chosen episode still on it.
    let whole = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!((whole.id, whole.only_items), (second.id, false));
    assert_eq!(w.states(&e), ["wanted", "wanted", far, "wanted", far, "deleted"]);

    // On a request for the series, a choice reaches past the episodes it keeps ahead. Taking it back
    // stops all of it.
    w.lifecycle.request_title(ana, false, other).unwrap();
    let ahead = w.lifecycle.request_episodes(ana, false, title, &[e[4]]).unwrap();
    assert_eq!((ahead.id, w.lifecycle.item_state(e[4]).unwrap()), (whole.id, ItemState::Wanted));
    w.lifecycle.cancel_request(ana, false, whole.id).unwrap();
    assert!(w.states(&e).iter().all(|s| *s != "wanted"), "{:?}", w.states(&e));
}

#[test]
fn a_chosen_episode_that_has_not_aired_waits_for_its_day() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "jit");
    let (title, _) = w.series("Dark", library, 1, "Returning Series");
    let coming: i64 =
        w.db.read().unwrap().query_row("SELECT id FROM item WHERE air_date = '2099-01-01'", [], |r| r.get(0)).unwrap();
    let request = w.lifecycle.request_episodes(ana, false, title, &[coming]).unwrap();
    assert_eq!((request.state.as_str(), request.item_ids), ("active", vec![coming]));
    assert_eq!(w.lifecycle.item_state(coming).unwrap(), ItemState::NotOnDisk);
    w.db.write().execute("UPDATE item SET air_date = '2020-02-02' WHERE id = ?1", [coming]).unwrap();
    w.lifecycle.top_up_all(None).unwrap();
    assert_eq!(w.lifecycle.item_state(coming).unwrap(), ItemState::Wanted);
}

#[test]
fn an_allowed_episode_does_not_open_the_rest_of_the_series() {
    let w = world(false);
    let (ana, boss) = (w.user("ana", "user"), w.user("boss", "admin"));
    let library = w.series_library("Shows", "keep");
    let (title, e) = w.series("Dark", library, 4, "Ended");
    w.settings.set("requests.need_approval", json!(true)).unwrap();
    let far = "not_on_disk";

    let first = w.lifecycle.request_episodes(ana, false, title, &[e[0]]).unwrap();
    assert_eq!((first.state.as_str(), w.states(&e)[0]), ("pending", far));
    w.lifecycle.approve_request(first.id, boss).unwrap();
    assert_eq!(w.states(&e), ["wanted", far, far, far]);

    // More of it waits in a request of its own; the first goes on.
    let more = w.lifecycle.request_episodes(ana, false, title, &[e[0], e[1]]).unwrap();
    assert_ne!(more.id, first.id);
    assert_eq!((more.state.as_str(), &more.item_ids), ("pending", &vec![e[1]]));
    assert!(w.lifecycle.set_scope(ana, false, first.id, &Default::default()).is_err());
    assert_eq!(w.states(&e), ["wanted", far, far, far]);

    // The same waiting request takes the whole series.
    let whole = w.lifecycle.request_title(ana, false, title).unwrap();
    assert_eq!((whole.id, whole.state.as_str(), whole.only_items), (more.id, "pending", false));
    assert_eq!(w.states(&e), ["wanted", far, far, far]);

    // Allowed: one request holds it all.
    let joined = w.lifecycle.approve_request(whole.id, boss).unwrap();
    assert_eq!((joined.id, joined.only_items), (first.id, false));
    assert_eq!(w.states(&e), ["wanted"; 4]);
    assert_eq!(w.lifecycle.requests(Some(ana)).unwrap().len(), 1);
    assert!(w.lifecycle.pending_requests(None).unwrap().is_empty());

    // Turned down, nothing of it is fetched.
    let (light, l) = w.series("Light", library, 2, "Ended");
    let no = w.lifecycle.request_episodes(ana, false, light, &[l[0]]).unwrap();
    w.lifecycle.decline_request(no.id, boss).unwrap();
    assert_eq!(w.states(&l), [far, far]);
}

#[test]
fn offline_downloads_fetch_all_missing_episodes_past_keep_ahead_and_hold_files_until_transferred() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.series_library("Shows", "jit");
    let (title, e) = w.series("Dark", library, 5, "Ended");
    w.settings.set("jit.keep_ahead", json!(2)).unwrap();
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();

    // Asking to download all 5 episodes for offline watching fetches every aired episode even
    // though keep_ahead is 2.
    let req = w.lifecycle.ensure_items_for_offline(ana, false, title, &e).unwrap().unwrap();
    assert_eq!(req.state, "active");
    assert_eq!(w.states(&e), ["wanted"; 5]);

    // Import episode 1, register a pending/ready offline transfer, and mark episode 1 watched.
    w.import(e[0], "Shows", library, "Dark/Season 01/S01E01.mkv");
    w.db.write()
        .execute(
            "INSERT INTO offline_download (token, user_id, device_key, title_id, item_id, quality, profile_json, state, created_at, updated_at)
             VALUES ('tok-1', ?1, 'd:1', ?2, ?3, 'original', '{}', 'ready', ?4, ?4)",
            ar_db::rusqlite::params![ana, title, e[0], now()],
        )
        .unwrap();
    w.lifecycle.record_watched(ana, e[0], now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(e[0]).unwrap(), ItemState::Watched);

    // While the device has not finished transferring the file, neither sweep() nor make_room()
    // may delete it.
    let report = w.lifecycle.sweep().unwrap();
    assert_eq!(report.deleted_files, 0);
    assert_eq!(w.lifecycle.item_state(e[0]).unwrap(), ItemState::Watched);

    // Once the device marks the transfer downloaded, sweep() cleans up the watched server copy.
    w.db.write().execute("UPDATE offline_download SET state = 'downloaded' WHERE item_id = ?1", [e[0]]).unwrap();
    let report = w.lifecycle.sweep().unwrap();
    assert_eq!(report.deleted_files, 1);
    assert_eq!(w.lifecycle.item_state(e[0]).unwrap(), ItemState::Deleted);
}

/// A kept version of the file of an item: its row, and its folder with one file in it.
fn kept_version(w: &World, item: i64, library: i64, folder: &str, bytes: i64) -> PathBuf {
    let made = w.data_dir.join("libraries").join(folder).join(".alphareign-versions/7-1");
    std::fs::create_dir_all(&made).unwrap();
    std::fs::write(made.join("film.mp4"), "a version").unwrap();
    w.db.write()
        .execute(
            "INSERT INTO media_version (media_file_id, item_id, library_id, name, state, folder, size_bytes, created_at, updated_at)
             SELECT id, item_id, ?2, 'Devices', 'ready', '.alphareign-versions/7-1', ?3, 1, 1 FROM media_file WHERE item_id = ?1",
            params![item, library, bytes],
        )
        .unwrap();
    made
}

#[test]
fn a_kept_version_does_not_have_an_original_deleted() {
    let w = world(true);
    w.settings.set("storage.budget_gb", json!(1)).unwrap();
    let ana = w.user("ana", "user");
    let library = w.library("Movies", "jit");
    let (title, item) = w.movie("Watched", library);
    w.lifecycle.request_title(ana, false, title).unwrap();
    let path = w.import(item, "Movies", library, "Watched.mkv");
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    w.db.write().execute("UPDATE media_file SET size_bytes = 600 * 1024 * 1024", []).unwrap();
    kept_version(&w, item, library, "Movies", 900 * 1024 * 1024);

    assert_eq!(w.lifecycle.space_needed().unwrap(), 0);
    assert_eq!(w.lifecycle.sweep().unwrap().deleted_files, 0);
    assert!(path.is_file());
}

#[test]
fn a_kept_version_goes_with_its_title_to_another_library() {
    let w = world(false);
    let admin = w.user("admin", "admin");
    let (movies, kids) = (w.library("Movies", "keep"), w.library("Kids Movies", "keep"));
    let (title, item) = w.movie("Bluey", movies);
    w.lifecycle.transition(item, ItemState::Wanted, None).unwrap();
    w.import(item, "Movies", movies, "Bluey (2024)/Bluey (2024).mkv");
    let old = kept_version(&w, item, movies, "Movies", 9);
    let new = w.data_dir.join("libraries/Kids Movies/.alphareign-versions/7-1");
    let library =
        || -> i64 { w.db.read().unwrap().query_row("SELECT library_id FROM media_version", [], |r| r.get(0)).unwrap() };

    // It cannot go there: the film stays where it is too.
    std::fs::create_dir_all(new.parent().unwrap().parent().unwrap()).unwrap();
    std::fs::write(new.parent().unwrap(), "a file in the way").unwrap();
    w.importer().move_title(title, kids, admin).unwrap_err();
    assert!(old.join("film.mp4").is_file() && library() == movies);
    assert!(w.data_dir.join("libraries/Movies/Bluey (2024)/Bluey (2024).mkv").is_file());

    std::fs::remove_file(new.parent().unwrap()).unwrap();
    w.importer().move_title(title, kids, admin).unwrap();
    assert!(new.join("film.mp4").is_file() && !old.exists());
    assert_eq!(library(), kids);
}

#[test]
fn on_a_full_disk_replaced_files_go_before_anything_else() {
    // Also where nothing is deleted after watching.
    for jit in [true, false] {
        let w = world(jit);
        let ana = w.user("ana", "user");
        let (movies, keep) = (w.library("Movies", if jit { "jit" } else { "keep" }), w.library("Kept", "keep"));
        let (title, item) = w.movie("Watched", movies);
        w.lifecycle.request_title(ana, false, title).unwrap();
        let watched = w.import(item, "Movies", movies, "Watched.mkv");
        let (title, other) = w.movie("Kept one", keep);
        w.lifecycle.request_title(ana, false, title).unwrap();
        let kept = w.import(other, "Kept", keep, "Kept one.mkv");
        w.lifecycle.record_watched(ana, item, now(), None).unwrap();
        let today = ar_lifecycle::replaced::day_name(now());
        let replaced = ["Movies", "Kept"].map(|library| {
            w.data_dir.join("libraries").join(library).join(".alphareign-replaced").join(&today).join("old.mkv")
        });
        for file in &replaced {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, [0; 2048]).unwrap();
        }
        w.lifecycle.sweep().unwrap();
        assert!(replaced.iter().all(|f| f.exists()), "there is room");

        // More than any disk has free: whatever may go would go.
        w.settings.set("storage.min_free_gb", json!(100_000)).unwrap();
        let report = w.lifecycle.sweep().unwrap();
        assert_eq!((report.deleted_files, report.freed_for_space), (2, 4096));
        assert!(replaced.iter().all(|f| !f.exists()) && watched.exists() && kept.exists());
        // Only then a watched file goes, and never one of a library that keeps its files.
        w.lifecycle.sweep().unwrap();
        assert!(watched.exists() != jit && kept.exists());
    }
}

// ----- what came by the import and is left alone (docs/takeover.md) ---------------------------

fn leave_alone(w: &World, title: i64) {
    w.db.write().execute("INSERT INTO hands_off_title (title_id, at) VALUES (?1, ?2)", [title, now()]).unwrap();
}

fn take_over(w: &World) {
    w.db.write().execute_batch("DELETE FROM hands_off_title; DELETE FROM hands_off_item").unwrap();
}

#[test]
fn a_title_left_alone_cannot_be_requested() {
    let w = world(true);
    let (admin, ana) = (w.user("admin", "admin"), w.user("ana", "user"));
    let (title, items) = w.series("Made Up Show", w.series_library("Shows", "jit"), 3, "Ended");
    leave_alone(&w, title);
    let refused = w.lifecycle.request_title(admin, true, title).unwrap_err().to_string();
    assert!(refused.starts_with("Made Up Show came with the import and is left alone until its takeover"), "{refused}");
    assert!(w.lifecycle.request_episodes(ana, false, title, &items).is_err());
    assert!(w.lifecycle.requests(None).unwrap().is_empty());

    // One that waits for a yes cannot get it.
    take_over(&w);
    w.settings.set("requests.need_approval", json!(true)).unwrap();
    let waiting = w.lifecycle.request_title(ana, false, title).unwrap();
    leave_alone(&w, title);
    assert!(w.lifecycle.approve_request(waiting.id, admin).is_err());
    assert_eq!(w.states(&items), ["not_on_disk"; 3]);
    take_over(&w);
    w.lifecycle.approve_request(waiting.id, admin).unwrap();
    assert!(w.states(&items).contains(&"wanted"));
}

#[test]
fn nothing_makes_a_missing_item_of_it_wanted() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let (title, items) = w.series("Made Up Show", w.series_library("Shows", "keep"), 3, "Ended");
    // The request was there first, and one episode came by the import.
    w.lifecycle.request_title(ana, false, title).unwrap();
    w.db.write().execute("UPDATE item SET state = 'not_on_disk'", []).unwrap();
    w.db.write().execute("INSERT INTO hands_off_item (item_id, at) VALUES (?1, 1)", [items[0]]).unwrap();
    w.lifecycle.top_up_all(None).unwrap();
    assert_eq!(w.states(&items), ["not_on_disk", "wanted", "wanted"]);
    assert!(w.lifecycle.transition(items[0], ItemState::Wanted, None).is_err());
    assert!(!w.lifecycle.want_item(items[0]).unwrap());
    w.lifecycle.search_items(&items).unwrap();
    assert_eq!(w.states(&items)[0], "not_on_disk");

    // All of it: neither by hand nor by a request that is still open.
    w.db.write().execute("UPDATE item SET state = 'not_on_disk'", []).unwrap();
    leave_alone(&w, title);
    w.lifecycle.top_up_all(None).unwrap();
    assert!(w.lifecycle.want_item(items[1]).is_err());
    assert_eq!(w.states(&items), ["not_on_disk"; 3]);
    take_over(&w);
    w.lifecycle.top_up_all(None).unwrap();
    assert_eq!(w.states(&items), ["wanted"; 3]);
}

#[test]
fn a_just_in_time_library_deletes_nothing_of_it() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Made Up Film", library);
    w.lifecycle.request_title(ana, false, title).unwrap();
    let file = w.import(item, "Now", library, "Made Up Film (2005)/film.mkv");
    leave_alone(&w, title);
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk, "no delete delay begins");
    // Nor does one that had begun before end with the file.
    w.db.write().execute("UPDATE item SET state = 'watched', state_changed_at = 0", []).unwrap();
    w.lifecycle.sweep().unwrap();
    assert!(file.exists());
    take_over(&w);
    w.lifecycle.sweep().unwrap();
    assert!(!file.exists());
}

#[test]
fn no_room_is_made_with_it() {
    let w = world(true);
    let ana = w.user("ana", "user");
    let library = w.library("Now", "jit");
    let (title, item) = w.movie("Made Up Film", library);
    w.lifecycle.request_title(ana, false, title).unwrap();
    let file = w.import(item, "Now", library, "Made Up Film (2005)/film.mkv");
    w.lifecycle.record_watched(ana, item, now(), None).unwrap();
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Watched);
    leave_alone(&w, title);
    // No disk has that much free.
    w.settings.set("storage.min_free_gb", json!(100_000)).unwrap();
    assert_eq!(w.lifecycle.make_room().unwrap().0, 0);
    assert!(file.exists());
    take_over(&w);
    assert_eq!(w.lifecycle.make_room().unwrap().0, 1);
    assert!(!file.exists());
}

#[test]
fn it_cannot_be_deleted_by_hand() {
    let w = world(true);
    let admin = w.user("admin", "admin");
    let library = w.library("Films", "keep");
    let (title, item) = w.movie("Made Up Film", library);
    w.lifecycle.transition(item, ItemState::Wanted, None).unwrap();
    let file = w.import(item, "Films", library, "Made Up Film (2005)/film.mkv");
    leave_alone(&w, title);
    for refused in [
        w.lifecycle.remove_file(item, admin, false, false).map(|_| ()),
        w.lifecycle.remove_file(item, admin, true, true).map(|_| ()),
        w.lifecycle.remove_title(title, admin).map(|_| ()),
    ] {
        assert!(refused.unwrap_err().to_string().contains("left alone until its takeover"));
    }
    assert!(file.exists());
    assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::OnDisk);
    take_over(&w);
    w.lifecycle.remove_title(title, admin).unwrap();
    assert!(!file.exists());
}

#[test]
fn a_file_the_old_app_replaced_leaves_what_lies_beside_it() {
    for left_alone in [true, false] {
        let w = world(true);
        let library = w.library("Films", "keep");
        let (title, item) = w.movie("Made Up Film", library);
        w.lifecycle.transition(item, ItemState::Wanted, None).unwrap();
        let file = w.import(item, "Films", library, "Made Up Film (2005)/film.mkv");
        let beside = file.with_file_name("film.en.srt");
        std::fs::write(&beside, "a line").unwrap();
        if left_alone {
            leave_alone(&w, title);
        }
        std::fs::remove_file(&file).unwrap();
        assert_eq!(w.lifecycle.forget_vanished_files().unwrap().gone, 1);
        assert_eq!(w.lifecycle.item_state(item).unwrap(), ItemState::Deleted);
        assert_eq!(beside.exists(), left_alone);
    }
}
