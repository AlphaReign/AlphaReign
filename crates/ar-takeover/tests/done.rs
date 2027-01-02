//! Done (docs/takeover.md, part 4): a test for each rule.

mod stand;
mod world;

use ar_takeover::done::{DONE, Done, Left, State, Status};
use ar_takeover::go::Only;
use ar_takeover::list::Side;
use serde_json::json;
use stand::*;
use world::*;

async fn ready() -> World {
    let w = household().await;
    list_of(&w, &[]).await;
    let_go(&w);
    w
}

fn done(s: &Stand) -> Done {
    Done::new(s.services.clone())
}

fn status(s: &Stand) -> Status {
    done(s).status().unwrap()
}

fn left<'a>(status: &'a Status, kind: &str) -> Option<&'a Left> {
    status.left.iter().find(|left| left.kind == kind)
}

fn messages(s: &Stand) -> (i64, i64) {
    (
        s.count(&format!("SELECT count(*) FROM notice WHERE kind = '{DONE}'")),
        s.count(&format!("SELECT count(*) FROM history WHERE kind = '{DONE}'")),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn done_is_said_only_when_it_is_true() {
    // Nothing was imported: there is nothing to say.
    let empty = world().await;
    let s = Stand::open_at(empty.db.path(), &empty.root);
    let is = status(&s);
    assert!(is.state == State::None && is.left.is_empty() && is.report.is_none());
    assert!(!done(&s).say().unwrap());

    let w = ready().await;
    let s = Stand::of(&w);
    // Before the Go, while it goes on, and after a part of it.
    assert_eq!((status(&s).state, left(&status(&s), "waits").unwrap().many), (State::Almost, 5));
    let todo = || left(&status(&s), "waits").unwrap().todo.clone();
    assert_eq!(todo(), "Look at the list, and press Go.");
    let film = w.find("Invented Film").unwrap();
    let go = s.press(Only::Title(film)).await;
    assert!(left(&status(&s), "going").is_some());
    s.go().work().await.unwrap();
    assert_eq!((status(&s).state, left(&status(&s), "waits").unwrap().many), (State::Almost, 4));
    assert!(!done(&s).say().unwrap());
    // All of it.
    s.through(Only::Everything).await;
    let is = status(&s);
    assert!(is.state == State::Done && is.left.is_empty(), "{is:#?}");
    assert!(done(&s).say().unwrap());
    assert!(status(&s).since.is_some());
    // One title is undone: it is not done any more.
    s.goes().undo(go, None).unwrap();
    assert!(left(&status(&s), "going").is_some());
    s.go().work().await.unwrap();
    let is = status(&s);
    assert_eq!((is.state, is.since, is.told.len()), (State::Almost, None, 1));
    assert!(left(&is, "waits").unwrap().some[0].contains("undone"));
    // The list from before does not offer it.
    assert_eq!(todo(), "Make the list again, look at it, and press Go.");
    let id: i64 = s.db().read().unwrap().query_row("SELECT max(id) FROM title", [], |r| r.get(0)).unwrap();
    let many = |many: i64| {
        let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                   INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
                     SELECT ?2 + i, 'movie', (SELECT min(id) FROM library), 'Made Up ' || i, 'x', 2020, 1 FROM n";
        s.db().write().execute(sql, [many, id]).unwrap();
        s.db().write().execute("INSERT INTO hands_off_title (title_id, at) SELECT id, 1 FROM title WHERE id > ?1", [id])
    };
    many(2501).unwrap();
    assert_eq!(left(&status(&s), "waits").unwrap().what, "2,502 titles wait for the takeover.");
}

#[tokio::test(flavor = "multi_thread")]
async fn almost_done_says_what_is_left() {
    let w = ready().await;
    let s = Stand::of(&w);
    // One title is different from the list.
    std::fs::write(s.root.join("Films").join(FILM), "another one").unwrap();
    s.through(Only::Everything).await;
    let is = status(&s);
    let held = left(&is, "held").unwrap();
    assert_eq!((is.state, held.many, is.left.len()), (State::Almost, 1, 1));
    assert!(held.some[0].starts_with("Invented Film") && held.some[0].contains("not as the list saw it"), "{held:?}");
    assert!(held.todo.contains("Make the list again") && !held.may_stay);

    // Kim was linked after the import: the marks are still to come.
    w.servers.link_account(w.jellyfin, w.kim, Some(("k1", "kim"))).unwrap();
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    let is = status(&s);
    let people = left(&is, "people").unwrap();
    assert_eq!((people.many, people.some[0].as_str(), people.may_stay), (1, "kim from Attic", true));
    // An import with them in it, and it is over.
    let both = ar_takeover::Choice { servers: vec![w.plex, w.jellyfin], ..w.everything() };
    let run = w.preview_of(&both).await;
    w.runs.start(run.id).unwrap();
    assert_eq!(w.takeover.work(run.id).await.unwrap().state, "done");
    list_of(&w, &[]).await;
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    assert_eq!(status(&s).state, State::Done, "{:#?}", status(&s).left);
    // An import that was stopped in the middle is open.
    s.db()
        .write()
        .execute_batch(
            "UPDATE takeover_run SET state = 'stopped' WHERE id = (SELECT max(id) FROM takeover_run);
             INSERT INTO takeover_line (run_id, part, plan, label) SELECT max(id), 'title', 'take', 'One' FROM takeover_run;",
        )
        .unwrap();
    assert_eq!(left(&status(&s), "import").unwrap().many, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn unmatched_files_are_named_before_done() {
    let w = household().await;
    w.file("Films/What Is This.mkv", 60);
    w.fake.apps.lock().unwrap().radarr.push(radarr_movie(999, "Unknown Film", Some("Unknown/unknown.mkv")));
    w.import().await;
    list_of(&w, &[]).await;
    let_go(&w);
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    let is = status(&s);
    let files = left(&is, "files").unwrap();
    assert!(files.some.iter().any(|name| name.contains("What Is This")), "{files:?}");
    assert!(files.some.iter().any(|name| name.contains("Unknown Film")), "{files:?}");
    assert!(files.may_stay && !done(&s).say().unwrap());
    // Somebody has seen them.
    let before = s.disk();
    done(&s).may_stay(None).unwrap();
    assert_eq!(status(&s).state, State::Done, "{:#?}", status(&s).left);
    assert!(done(&s).say().unwrap());
    assert!(s.disk() == before, "nothing of them is touched");

    // One that is not there any more is not named.
    let s = Stand::of(&w);
    std::fs::remove_file(s.root.join("Films/What Is This.mkv")).unwrap();
    assert!(!left(&status(&s), "files").unwrap().some.iter().any(|name| name.contains("What Is This")));
}

#[tokio::test(flavor = "multi_thread")]
async fn each_old_app_gets_its_own_answer() {
    let w = ready().await;
    let connections = ar_sources::Connections::new(w.db.clone());
    connections.save(None, "shoko", "Shoko", "http://127.0.0.1:1", "key").unwrap();
    let s = Stand::of(&w);
    let films = w.count("SELECT id FROM library WHERE folder = 'Films'");
    s.through(Only::Library(films)).await;
    let is = status(&s);
    let app = |kind: &str| is.apps.iter().find(|app| app.kind == kind).unwrap();
    // Every film is taken over, and the show is not.
    assert!(!app("radarr").needed && app("radarr").says[0].contains("looks after everything"), "{:?}", app("radarr"));
    assert!(app("radarr").off.as_ref().unwrap().contains("deletes nothing"));
    assert!(app("sonarr").needed && app("sonarr").says[0].contains("1 title"), "{:?}", app("sonarr"));
    assert!(app("sonarr").off.is_none());
    // Shoko does what nobody else does yet.
    assert!(app("shoko").says[0].contains("Only Shoko asks AniDB"));
    w.settings.set("anidb.enabled", json!(true)).unwrap();
    let s = Stand::of(&w);
    let shoko = status(&s).apps.into_iter().find(|app| app.kind == "shoko").unwrap();
    assert!(shoko.says[0].contains("AlphaReign knows") && shoko.says[1].contains("MyList"), "{shoko:?}");
    // An app that was added later, and never read.
    connections.save(None, "radarr", "Second", "http://127.0.0.1:1", "key").unwrap();
    let s = Stand::of(&w);
    let is = status(&s);
    let second = is.apps.iter().find(|app| app.name == "Second").unwrap();
    assert!(second.needed && second.says[0].contains("never imported"), "{second:?}");
    assert!(left(&is, "apps").unwrap().what.contains("Second"));
}

/// One film is in the media folder, and its takeover is over. Radarr has forty more in a folder that is not in it.
async fn one_of_many() -> World {
    let w = not_imported().await;
    for folder in [FILM2, "Named.Film.2010.1080p.WEB.x264-GRP.mkv"] {
        std::fs::remove_file(w.root.join("Films").join(folder)).unwrap();
    }
    std::fs::remove_dir_all(w.root.join("Shows")).unwrap();
    {
        let mut apps = w.fake.apps.lock().unwrap();
        apps.sonarr.clear();
        apps.radarr.truncate(1);
        for id in MANY.take(40) {
            apps.radarr.push(radarr_movie(
                id,
                &format!("Film No {id}"),
                Some(&format!("Film No {id} (2011)/film.mkv")),
            ));
        }
    }
    w.import().await;
    list_of(&w, &[]).await;
    let_go(&w);
    w
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_with_files_alphareign_does_not_see_is_still_needed() {
    let w = one_of_many().await;
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    let radarr = || status(&s).apps.into_iter().find(|app| app.kind == "radarr").unwrap();
    let is = radarr();
    assert!(is.needed && is.off.is_none(), "{is:?}");
    assert!(is.says[0].contains("40 files that AlphaReign does not find in the media folder"), "{is:?}");
    // An import from before this was written down says it with its words only.
    s.db().write().execute("UPDATE takeover_line SET data = '\"none\"' WHERE plan = 'skip'", []).unwrap();
    assert_eq!(radarr(), is);

    // What is most likely the cause comes first, and not that they may stay.
    let now = status(&s);
    let unseen = left(&now, "unseen").unwrap();
    // Two more are only known to Plex. They are not the app's.
    assert_eq!((unseen.many, unseen.may_stay), (42, true));
    assert!(unseen.todo.starts_with("Most likely the folder they are in is not in the media folder yet"), "{unseen:?}");
    assert!(left(&now, "files").is_none(), "{now:#?}");

    // Somebody says so, and it still says how many.
    done(&s).may_stay(None).unwrap();
    let is = radarr();
    assert!(!is.needed && is.off.is_some(), "{is:?}");
    assert!(is.says[0].contains("40 files") && is.says[0].contains("as you said"), "{is:?}");
    assert!(!is.says.iter().any(|says| says.contains("everything")), "{is:?}");
    assert!(done(&s).say().unwrap());
    let told = s.rows("SELECT message FROM notice WHERE kind = 'takeover_done'").join("");
    assert!(told.contains("40 files"), "{told}");

    // One more that it does not see: it is needed again.
    s.db()
        .write()
        .execute(
            "INSERT INTO takeover_line (run_id, part, plan, label, why, shown, data)
             SELECT run_id, part, plan, 'Another Film (2012)', why, shown, data FROM takeover_line
              WHERE label = 'Film No 1000' AND part = 'file'",
            [],
        )
        .unwrap();
    let is = radarr();
    assert!(is.needed && is.says[0].contains("It has 1 file that"), "{is:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_that_is_missing_is_named_and_each_kind_may_stay_for_itself() {
    let w = one_of_many().await;
    w.file("Films/What Is This.mkv", 60);
    w.import().await;
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    let now = status(&s);
    assert!(left(&now, "unseen").unwrap().todo.contains("Radarr keeps them in /movies."), "{now:#?}");
    assert_eq!(left(&now, "files").unwrap().many, 1);
    // That one may stay. The others are not waved through with it.
    done(&s).may_stay(Some(&["files".to_string()])).unwrap();
    let now = status(&s);
    assert!(left(&now, "files").is_none() && left(&now, "unseen").unwrap().many == 42, "{now:#?}");
    assert!(now.apps.iter().any(|app| app.kind == "radarr" && app.needed));
    // The folder is there now: they come in, and nothing of them is left.
    for id in MANY.take(40) {
        w.file(&format!("Films/Film No {id} (2011)/film.mkv"), 60);
    }
    w.import().await;
    list_of(&w, &[]).await;
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    let now = status(&s);
    assert_eq!(left(&now, "unseen").unwrap().many, 2, "those of Plex: {now:#?}");
    assert!(now.apps.iter().any(|app| app.kind == "radarr" && !app.needed));
}

#[tokio::test(flavor = "multi_thread")]
async fn plex_may_stay() {
    let w = ready().await;
    let s = Stand::of(&w);
    for after in [false, true] {
        if after {
            s.through(Only::Everything).await;
            assert!(done(&s).say().unwrap());
        }
        let is = status(&s);
        assert_eq!(is.players.len(), 2);
        assert!(is.players.iter().all(|player| player.says.contains("can stay for as long as you like")));
        assert!(!is.apps.iter().any(|app| matches!(app.kind.as_str(), "plex" | "jellyfin")));
    }
    let said = s.rows("SELECT message FROM notice UNION ALL SELECT message FROM history");
    assert!(said.iter().any(|message| message.contains("is done")));
    for message in said {
        assert!(!["Plex", "Jellyfin", "Den", "Attic"].iter().any(|name| message.contains(name)), "{message}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn done_removes_nothing() {
    let w = ready().await;
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    let what = |s: &Stand| {
        let counts =
            ["import_source", "media_server", "linked_account", "takeover_app", "media_file", "request", "title"]
                .map(|table| s.count(&format!("SELECT count(*) FROM {table}")));
        (s.disk(), s.folders(), s.rules(), counts)
    };
    let before = what(&s);
    let asked = w.fake.seen.lock().unwrap().len();
    assert!(done(&s).say().unwrap());
    done(&s).may_stay(None).unwrap();
    assert!(what(&s) == before);
    assert_eq!(w.fake.seen.lock().unwrap().len(), asked, "no app is asked or told");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_report_stays() {
    let w = ready().await;
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    assert!(done(&s).say().unwrap());
    let is = status(&s);
    let report = is.report.unwrap();
    let of = |what: &str| {
        let beside = report.files.iter().find(|beside| beside.what == what).unwrap();
        (beside.planned, beside.done)
    };
    assert_eq!((report.titles, report.states["done"]), (5, 5));
    assert_eq!((of("renamed"), of("moved")), ((2, 2), (4, 4)));
    // Asked for, and not there yet: that does not hold it up.
    assert_eq!(of("fetched"), (2, 0));
    assert_eq!(is.told[0].report, report);
    // One arrives. The report says so, and the one that was kept is as it was.
    s.db()
        .write()
        .execute_batch(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
             SELECT i.id, t.library_id, 'New/new.mkv', 5, 4000000000 FROM item i JOIN title t ON t.id = i.title_id
              WHERE i.state = 'wanted' LIMIT 1;",
        )
        .unwrap();
    // The lists of a Go are never thrown away.
    for _ in 0..8 {
        s.db().write().execute("INSERT INTO takeover_list (state, created_at) VALUES ('ready', 1)", []).unwrap();
    }
    ar_takeover::list::Lists::new(s.db().clone()).begin(s.sam, &Default::default()).unwrap();
    let is = status(&s);
    let now = is.report.unwrap();
    let fetched = now.files.iter().find(|beside| beside.what == "fetched").unwrap();
    assert_eq!((fetched.planned, fetched.done), (2, 1));
    assert_eq!(is.told[0].report, report);
}

#[tokio::test(flavor = "multi_thread")]
async fn done_is_told_once() {
    let w = ready().await;
    let mut s = Stand::of(&w);
    s.db()
        .write()
        .execute(
            "INSERT INTO notification (name, kind, url, events, enabled, created_at) VALUES ('x', 'webhook', 'http://127.0.0.1:1', '[]', 1, 1)",
            [],
        )
        .unwrap();
    let go = s.through(Only::Everything).await.id;
    for _ in 0..3 {
        done(&s).say().unwrap();
    }
    assert_eq!(messages(&s), (1, 1));
    let told = format!("SELECT count(*) FROM job WHERE kind = 'notify' AND payload LIKE '%{DONE}%'");
    assert_eq!(s.count(&told), 1);
    // The server stopped before it was said: it is said at the next look.
    s.db()
        .write()
        .execute_batch("UPDATE takeover_done SET told = 0; DELETE FROM notice; DELETE FROM history;")
        .unwrap();
    assert!(done(&s).say().unwrap());
    assert!(!done(&s).say().unwrap());
    assert_eq!(messages(&s), (1, 1));
    // Something else is taken over later: once more.
    s.db()
        .write()
        .execute_batch("UPDATE takeover_done SET at = at - 100; UPDATE takeover_go SET created_at = created_at - 100;")
        .unwrap();
    s.undone(go).await;
    assert!(!done(&s).say().unwrap());
    s.list = s.list_again().await;
    s.through(Only::Everything).await;
    assert!(done(&s).say().unwrap());
    assert!(!done(&s).say().unwrap());
    assert_eq!((messages(&s), status(&s).told.len()), ((2, 2), 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn files_that_were_left_alone_on_purpose_do_not_hold_it_up() {
    let w = household().await;
    // The show was AlphaReign's before, just-in-time; one file of it came with the import.
    w.db.write()
        .execute_batch(&format!(
            "UPDATE library SET retention = 'jit' WHERE folder = 'Shows';
             DELETE FROM hands_off_title WHERE title_id = {show};
             INSERT INTO hands_off_item (item_id, at)
                 SELECT min(i.id), {ADDED} FROM item i JOIN media_file f ON f.item_id = i.id WHERE i.title_id = {show};",
            show = w.find("Invented Show").unwrap()
        ))
        .unwrap();
    list_of(&w, &[]).await;
    let_go(&w);
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    let is = status(&s);
    assert_eq!((is.state, is.stays), (State::Done, 1), "{:#?}", is.left);
    // Chosen otherwise, none stays.
    let library = w.count("SELECT id FROM library WHERE folder = 'Shows'");
    list_of(&w, &[(&format!("jit:{library}"), Side::Ours)]).await;
    let s = Stand::of(&w);
    s.through(Only::Everything).await;
    assert_eq!((status(&s).state, status(&s).stays), (State::Done, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn done_says_what_goes_later() {
    let w = household().await;
    w.settings.set("jit.delete_delay_hours", json!(72)).unwrap();
    // Sam asked for the show and has watched all of it, and just-in-time is chosen for it.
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
                 SELECT {sam}, i.id, {SEEN} FROM item i JOIN media_file f ON f.item_id = i.id WHERE i.title_id = {show};",
            sam = w.sam,
            show = w.find("Invented Show").unwrap()
        ))
        .unwrap();
    let library = w.count("SELECT id FROM library WHERE folder = 'Shows'");
    list_of(&w, &[(&format!("jit:{library}"), Side::Ours)]).await;
    let_go(&w);
    let s = Stand::of(&w);
    let ahead = s.go().ahead(s.list, Only::Everything).unwrap();
    assert!(ahead.deleted > 0 && status(&s).goes_later.is_none(), "nothing is taken over yet");
    s.through(Only::Everything).await;
    // It is done: nobody has to do anything. But it does not keep quiet about the files.
    let is = status(&s);
    let later = is.goes_later.clone().unwrap();
    assert_eq!((is.state, is.left.len()), (State::Done, 0));
    assert_eq!((later.files as i64, later.bytes), (ahead.deleted, ahead.deleted_bytes));
    assert!(later.says.contains("still there") && later.says.contains("when the delay after watching is over"));
    assert!(done(&s).say().unwrap());
    let message = s.rows(&format!("SELECT message FROM history WHERE kind = '{DONE}'")).remove(0);
    assert!(message.contains(&later.says), "{message}");
    // The delay is over, they go, and nothing is said of them any more.
    s.services.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    s.services.lifecycle.sweep().unwrap();
    assert_eq!(status(&s).goes_later, None);
    assert_eq!(status(&s).state, State::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_question_needs_one_connection_at_a_time() {
    let w = ready().await;
    let s = Stand::of(&w);
    let usual = status(&s);
    // Seven of the eight are with others. One that asked for a second while it has the last would wait until it fails.
    let _others: Vec<_> = (0..7).map(|_| s.services.db.read().unwrap()).collect();
    let now = status(&s);
    assert_eq!((now.state, now.left.len()), (usual.state, usual.left.len()));
}
