//! The list of what AlphaReign will do with the files (docs/takeover.md, part 2): a test for each rule.

mod world;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ar_db::rusqlite::params;
use ar_indexers::Indexers;
use ar_jobs::Jobs;
use ar_rules::FileRules;
use ar_sources::AppKind;
use ar_stream::Streaming;
use ar_takeover::TakeoverError;
use ar_takeover::list::{
    AppRead, Choices, List, ListFile, ListMaker, Lists, Rule, Scope, Services, Side, Stage, Summary, What, take_over,
};
use serde_json::{Value, json};
use world::*;

trait Listed {
    async fn list(&self, choices: &[(&str, Side)]) -> (List, Summary);
    fn files_of(&self, list: &List, what: What) -> Vec<(String, ListFile)>;
    fn services(&self) -> Services;
}

fn data_dir(w: &World) -> std::path::PathBuf {
    w.db.path().parent().unwrap().to_path_buf()
}

fn chosen(choices: &[(&str, Side)]) -> Choices {
    choices.iter().map(|(key, side)| (key.to_string(), *side)).collect()
}

impl Listed for World {
    async fn list(&self, choices: &[(&str, Side)]) -> (List, Summary) {
        let lists = Lists::new(self.db.clone());
        let begun = lists.begin(self.sam, &chosen(choices)).unwrap();
        let list = ListMaker::new(self.db.clone(), &data_dir(self), &self.root).work(begun.id).await.unwrap();
        assert_eq!(list.state, "ready", "{:?}", list.error);
        let summary = list.summary.clone().unwrap();
        (list, summary)
    }

    /// The files of a list that become something, each with its title.
    fn files_of(&self, list: &List, what: What) -> Vec<(String, ListFile)> {
        let lists = Lists::new(self.db.clone());
        lists
            .titles(list.id, Some(what), 0, 500)
            .unwrap()
            .into_iter()
            .flat_map(|t| {
                let files = lists.files(list.id, t.title_id, Some(what)).unwrap();
                files.into_iter().map(move |f| (t.title.clone(), f))
            })
            .collect()
    }

    /// AlphaReign's services on the real database.
    fn services(&self) -> Services {
        let jobs = Jobs::new(self.db.clone(), 1);
        let indexers = Indexers::new(self.db.clone(), jobs.clone(), self.catalog.clone(), self.lifecycle.clone());
        let streaming = Streaming::new(self.db.clone(), self.settings.clone(), data_dir(self), Arc::new(|_| None));
        Services {
            db: self.db.clone(),
            jobs: jobs.clone(),
            settings: self.settings.clone(),
            catalog: self.catalog.clone(),
            lifecycle: self.lifecycle.clone(),
            importer: self.importer.clone(),
            rules: FileRules::new(self.db.clone(), jobs, self.lifecycle.clone(), indexers.clone(), streaming),
            indexers,
        }
    }
}

fn labels(files: &[(String, ListFile)]) -> Vec<String> {
    files
        .iter()
        .map(|(title, f)| if f.label == *title { title.clone() } else { format!("{title} {}", f.label) })
        .collect()
}

fn rule<'a>(summary: &'a Summary, key: &str) -> &'a Rule {
    summary.rules.iter().find(|r| r.key == key).unwrap_or_else(|| panic!("no {key} in {:#?}", summary.rules))
}

/// A profile as the apps list it: the worst first. `up_to` is the quality that is good enough.
fn app_profile(id: i64, name: &str, best_first: &[&str], up_to: &str) -> Value {
    let items: Vec<Value> = best_first
        .iter()
        .rev()
        .map(|q| json!({"quality": {"id": number(q), "name": q}, "items": [], "allowed": true}))
        .collect();
    json!({"id": id, "name": name, "upgradeAllowed": true, "cutoff": number(up_to), "minFormatScore": 0,
           "cutoffFormatScore": 0, "formatItems": [], "items": items})
}

fn number(quality: &str) -> i64 {
    quality.bytes().map(i64::from).sum()
}

fn uses_profile(w: &World, id: i64) {
    let mut apps = w.fake.apps.lock().unwrap();
    for title in &mut apps.radarr {
        title["qualityProfileId"] = json!(id);
    }
}

fn says(w: &World, app: &'static str, what: &'static str, value: Value) {
    w.fake.apps.lock().unwrap().rules.insert((app, what), value);
}

fn quality(w: &World, title: &str, quality: &str) {
    let id = w.find(title).unwrap();
    w.db.write()
        .execute(
            "UPDATE media_file SET quality = ?1 WHERE item_id IN (SELECT id FROM item WHERE title_id = ?2)",
            params![quality, id],
        )
        .unwrap();
}

fn library(w: &World, folder: &str) -> ar_catalog::Library {
    w.catalog.libraries().unwrap().into_iter().find(|l| l.folder == folder).unwrap()
}

fn just_in_time(w: &World, folder: &str) -> i64 {
    let library = library(w, folder);
    w.db.write().execute("UPDATE library SET retention = 'jit' WHERE id = ?1", [library.id]).unwrap();
    library.id
}

/// Everybody's marks from before the import, on every item with a file.
fn all_seen_before(w: &World) {
    w.db.write()
        .execute_batch(&format!(
            "INSERT OR REPLACE INTO watch_state (user_id, item_id, played_at, history_at)
             SELECT u.id, f.item_id, {SEEN}, {ADDED} + 100000000 FROM user u, media_file f"
        ))
        .unwrap();
}

/// The show was here before, just-in-time: Sam asked for it, its two files came with the import, and Sam has watched
/// both since.
fn asked_and_watched(w: &World) -> i64 {
    let library = just_in_time(w, "Shows");
    let show = w.find("Invented Show").unwrap();
    let conn = w.db.write();
    conn.execute("DELETE FROM hands_off_title WHERE title_id = ?1", [show]).unwrap();
    conn.execute(
        "INSERT INTO request (user_id, title_id, state, created_at) VALUES (?1, ?2, 'active', ?3)",
        params![w.sam, show, ADDED],
    )
    .unwrap();
    let request = conn.last_insert_rowid();
    for (table, of) in [
        ("hands_off_item (item_id, at)", format!("i.id, {ADDED}")),
        ("request_item (request_id, item_id)", format!("{request}, i.id")),
        ("watch_state (user_id, item_id, played_at)", format!("{}, i.id, {SEEN}", w.sam)),
    ] {
        conn.execute(
            &format!(
                "INSERT INTO {table} SELECT {of} FROM item i JOIN media_file f ON f.item_id = i.id WHERE i.title_id = ?1"
            ),
            [show],
        )
        .unwrap();
    }
    library
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_says_what_becomes_of_each_file() {
    let w = world().await;
    w.import().await;
    let (list, summary) = w.list(&[]).await;
    assert!(!summary.only_looking);
    assert_eq!(summary.files.files, 4);
    assert_eq!(summary.files.bytes, 160 * MIB as i64);
    // The film whose folder is right gets another file name; the episodes' folder has no year.
    let renamed = w.files_of(&list, What::Renamed);
    assert_eq!(labels(&renamed), ["Invented Film (1999)", "Made Up Film (2005)"]);
    assert_eq!(renamed[1].1.path.as_deref(), Some(FILM2));
    assert!(renamed[1].1.becomes.as_deref().unwrap().starts_with("Made Up Film (2005)/Made Up Film (2005)"));
    assert_eq!(renamed[1].1.rule, "names");
    let moved = w.files_of(&list, What::Moved);
    assert_eq!(labels(&moved), ["Invented Show (2015) S01E01", "Invented Show (2015) S01E02"]);
    assert!(moved[0].1.becomes.as_deref().unwrap().starts_with("Invented Show (2015)/Season 01/"), "{moved:?}");
    // Radarr waits for a film.
    let fetched = w.files_of(&list, What::Fetched);
    assert_eq!(labels(&fetched), ["Waiting Film (2020)"]);
    assert!(fetched[0].1.why.contains("Radarr waits for it"));
    assert_eq!(summary.fetched_bytes, Some(60 * MIB as i64));
    // With theirs the names stay.
    let (list, summary) = w.list(&[("names", Side::Theirs)]).await;
    assert!(w.files_of(&list, What::Renamed).is_empty() && w.files_of(&list, What::Moved).is_empty());
    assert_eq!(rule(&summary, "names").chosen, Some(Side::Theirs));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_and_the_run_decide_the_same() {
    let w = world().await;
    w.import().await;
    let films = library(&w, "Films");
    let shows = asked_and_watched(&w);
    quality(&w, "Invented Film", "HDTV-720p");
    quality(&w, "Made Up Film", "Bluray-1080p");
    w.db.write()
        .execute(
            "UPDATE library SET convert = ?1 WHERE id = ?2",
            params![
                json!({"video": "h265", "max_height": 0, "maxHeight": 0, "audio": "keep", "container": "mkv", "quality": "medium"}).to_string(),
                films.id
            ],
        )
        .unwrap();
    w.db.write()
        .execute(
            "UPDATE media_file SET media_info = ?1 WHERE path = ?2",
            params![json!({"videoCodec": "h264", "audioCodec": "aac", "height": 1080}).to_string(), FILM],
        )
        .unwrap();
    w.db.write()
        .execute(
            "UPDATE media_file SET media_info = ?1 WHERE path = ?2",
            params![json!({"videoCodec": "hevc", "audioCodec": "aac", "height": 1080}).to_string(), FILM2],
        )
        .unwrap();
    says(&w, "radarr", "qualityprofile", json!([app_profile(7, "HD", &["Bluray-1080p", "HDTV-720p"], "Bluray-1080p")]));
    uses_profile(&w, 7);
    w.fake.apps.lock().unwrap().sonarr[0]["seasons"] =
        json!([{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": true}]);
    w.settings.set("jit.delete_delay_hours", json!(0)).unwrap();
    let choices = [(format!("jit:{shows}"), Side::Ours)];
    let choices: Vec<(&str, Side)> = choices.iter().map(|(key, side)| (key.as_str(), *side)).collect();
    let (list, summary) = w.list(&choices).await;
    let of = |what: What| -> BTreeMap<String, ListFile> {
        w.files_of(&list, what).into_iter().map(|(title, f)| (format!("{title} {}", f.label), f)).collect()
    };

    // Now the same for real: the rules are taken over on the real database, and the real functions do their work.
    let services = w.services();
    let mut apps = Vec::new();
    for source in ar_sources::Connections::new(w.db.clone()).list().unwrap() {
        let (rules, titles) = source.client().unwrap().rules().await.unwrap();
        apps.push(AppRead {
            id: source.id,
            kind: AppKind::parse(&source.kind).unwrap(),
            name: source.name,
            rules,
            titles,
            let_go: vec![],
        });
    }
    let scope = Scope::of(&w.db).unwrap();
    take_over(&services, &scope, &apps, &chosen(&choices), w.sam, Stage::All).unwrap();

    // Looked for better: what the search of the night plans.
    let better: BTreeSet<Option<i64>> = of(What::Better).values().map(|f| f.media_file_id).collect();
    services.rules.begin_now().unwrap();
    let planned: BTreeSet<Option<i64>> = {
        let conn = w.db.read().unwrap();
        let mut stmt = conn
            .prepare("SELECT (SELECT id FROM media_file f WHERE f.item_id = n.item_id) FROM night_item n WHERE why != 'missing'")
            .unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(better.len(), 1);
    assert_eq!(better, planned);
    // The show was AlphaReign's before. What is missing of it is no matter of the takeover.
    let missing = w.count(
        "SELECT count(*) FROM night_item n JOIN item i ON i.id = n.item_id JOIN title t ON t.id = i.title_id
          WHERE n.why = 'missing' AND t.kind = 'movie'",
    );
    assert_eq!((of(What::Fetched).len() as i64, missing), (1, 1));

    // Converted: what the conversion picks, and would change.
    let converted: Vec<i64> = of(What::Converted).values().filter_map(|f| f.media_file_id).collect();
    let waits = services.importer.would_convert().unwrap();
    assert_eq!(converted, waits.iter().map(|(file, _)| *file).collect::<Vec<_>>());
    assert_eq!(converted.len(), 1);

    // Deleted: what the sweep takes off the disk.
    let before = w.files();
    w.lifecycle.sweep().unwrap();
    let after = w.files();
    let gone: BTreeSet<&String> = before.keys().filter(|path| !after.contains_key(*path)).collect();
    let listed: BTreeSet<String> =
        of(What::Deleted).values().map(|f| format!("Shows/{}", f.path.clone().unwrap())).collect();
    assert_eq!(listed.iter().collect::<BTreeSet<_>>(), gone);
    assert_eq!(listed.len(), 2);
    assert_eq!(rule(&summary, &format!("jit:{shows}")).deletes, Some((2, 40 * MIB as i64)));

    // Renamed and moved: where the files are afterwards.
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for what in [What::Renamed, What::Moved] {
        names.extend(of(what).into_values().map(|f| (f.path.unwrap(), f.becomes.unwrap())));
    }
    for title in ["Invented Film", "Made Up Film"] {
        services.importer.rename_apply(w.find(title).unwrap()).unwrap();
    }
    let now: BTreeSet<String> = w.files().into_keys().map(|p| p.replace("Films/", "")).collect();
    assert_eq!(now, names.values().cloned().collect());
    for name in &now {
        assert!(w.root.join("Films").join(name).is_file(), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_writes_nothing() {
    let w = world().await;
    w.import().await;
    let shows = asked_and_watched(&w);
    says(&w, "radarr", "qualityprofile", json!([app_profile(7, "HD", &["Bluray-1080p"], "Bluray-1080p")]));
    uses_profile(&w, 7);
    let (known, disk) = (w.everything_known(), w.on_the_disk());
    w.fake.seen.lock().unwrap().clear();
    let (_, summary) = w.list(&[(&format!("jit:{shows}"), Side::Ours)]).await;
    assert!(summary.counts["deleted"].files > 0 && summary.counts["fetched"].files > 0);
    let now = w.everything_known();
    for (table, rows) in &known {
        assert_eq!(&now[table], rows, "{table}");
    }
    assert_eq!(known.len(), now.len());
    assert_eq!(w.on_the_disk(), disk);
    assert!(w.fake.seen.lock().unwrap().iter().all(|request| request.starts_with("GET ")));
    // The copy is gone.
    let left: Vec<String> = std::fs::read_dir(data_dir(&w))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("takeover-list"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_a_stop_left_goes_at_the_next_start() {
    let w = world().await;
    let copy = data_dir(&w).join("takeover-list.db");
    std::fs::write(&copy, "left").unwrap();
    std::fs::write(data_dir(&w).join("takeover-list.db-wal"), "left").unwrap();
    let maker = ListMaker::new(w.db.clone(), &data_dir(&w), &w.root);
    assert!(!copy.exists() && !data_dir(&w).join("takeover-list.db-wal").exists());
    // A list that was being made then is made by its job, which runs again.
    let begun = Lists::new(w.db.clone()).begin(w.sam, &Choices::new()).unwrap();
    assert_eq!(maker.work(begun.id).await.unwrap().state, "ready");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_is_never_chosen_beforehand() {
    let w = world().await;
    w.import().await;
    let key = format!("jit:{}", asked_and_watched(&w));
    let (list, summary) = w.list(&[]).await;
    assert!(w.files_of(&list, What::Deleted).is_empty());
    // They stay left alone, and before anybody chooses it, it says how many files would go.
    let stays = w.files_of(&list, What::Stays);
    assert_eq!(stays.len(), 2);
    assert!(stays[0].1.why.contains("left alone"), "{stays:?}");
    assert_eq!(rule(&summary, &key).chosen, Some(Side::Theirs));
    assert_eq!(rule(&summary, &key).deletes, Some((2, 40 * MIB as i64)));
    let (list, summary) = w.list(&[(&key, Side::Ours)]).await;
    assert_eq!(w.files_of(&list, What::Deleted).len(), 2);
    assert_eq!(rule(&summary, &key).deletes, Some((2, 40 * MIB as i64)));
    // No other rule that can be chosen deletes: each the other way round, and nothing goes.
    for rule in &summary.rules {
        if let Some(side) = rule.chosen.filter(|_| rule.key != key) {
            let other = if side == Side::Ours { Side::Theirs } else { Side::Ours };
            let (list, _) = w.list(&[(&rule.key, other)]).await;
            assert!(w.files_of(&list, What::Deleted).is_empty(), "{}", rule.key);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_show_watched_to_its_end_is_counted_among_what_goes() {
    let w = world().await;
    w.import().await;
    let library = asked_and_watched(&w);
    // Also what has no file: then nothing is left to ask for, and the request is over.
    w.db.write()
        .execute(
            "INSERT OR IGNORE INTO watch_state (user_id, item_id, played_at) SELECT ?1, id, ?2 FROM item WHERE title_id = ?3",
            params![w.sam, SEEN, w.find("Invented Show").unwrap()],
        )
        .unwrap();
    let key = format!("jit:{library}");
    let (_, summary) = w.list(&[]).await;
    assert_eq!(rule(&summary, &key).deletes.unwrap().0, 2);
    let (list, _) = w.list(&[(&key, Side::Ours)]).await;
    assert_eq!(w.files_of(&list, What::Deleted).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_waits_to_be_deleted_counts_as_deleted() {
    let w = world().await;
    w.import().await;
    let shows = asked_and_watched(&w);
    w.settings.set("jit.delete_delay_hours", json!(72)).unwrap();
    let (list, _) = w.list(&[(&format!("jit:{shows}"), Side::Ours)]).await;
    let gone = w.files_of(&list, What::Deleted);
    assert_eq!(gone.len(), 2);
    assert!(gone[0].1.why.contains("when the delay is over"));
}

#[tokio::test(flavor = "multi_thread")]
async fn history_deletes_nothing_in_the_list() {
    let w = world().await;
    w.import().await;
    let (films, shows) = (just_in_time(&w, "Films"), just_in_time(&w, "Shows"));
    all_seen_before(&w);
    let (films, shows) = (format!("jit:{films}"), format!("jit:{shows}"));
    w.fake.apps.lock().unwrap().sonarr[0]["seasons"] = json!([{"seasonNumber": 1, "monitored": true}]);
    // Everything was seen, and every library is just-in-time: nothing goes, whether somebody asks for it now or not.
    for asks in [Side::Theirs, Side::Ours] {
        let (radarr, sonarr) = (format!("wanted:{}", w.radarr), format!("wanted:{}", w.sonarr));
        let (list, summary) =
            w.list(&[(&films, Side::Ours), (&shows, Side::Ours), (&radarr, asks), (&sonarr, asks)]).await;
        assert!(w.files_of(&list, What::Deleted).is_empty());
        assert_eq!(rule(&summary, &shows).deletes, Some((0, 0)));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn taking_a_rule_over_changes_no_profile_in_use() {
    let w = world().await;
    w.import().await;
    let before = serde_json::to_value(w.catalog.quality_profiles().unwrap()).unwrap();
    let films = library(&w, "Films");
    let format = json!({"id": 3, "name": "Good group", "specifications": [{"implementation": "ReleaseGroupSpecification",
        "negate": false, "required": false, "fields": [{"name": "value", "value": "^GOOD$"}]}]});
    let mut profile = app_profile(7, "HD", &["Bluray-1080p", "WEBDL-1080p", "HDTV-720p"], "WEBDL-1080p");
    profile["formatItems"] = json!([{"format": 3, "name": "Good group", "score": 50}]);
    says(&w, "radarr", "customformat", json!([format]));
    says(&w, "radarr", "qualityprofile", json!([profile]));
    uses_profile(&w, 7);
    quality(&w, "Invented Film", "HDTV-720p");
    quality(&w, "Made Up Film", "WEB-1080p");
    let key = format!("profile:{}:7", w.radarr);
    let (list, summary) = w.list(&[]).await;
    assert_eq!(rule(&summary, &key).chosen, Some(Side::Theirs));
    assert_eq!(rule(&summary, &key).verdict, "differs");
    let better = w.files_of(&list, What::Better);
    assert_eq!(labels(&better), ["Invented Film (1999)"]);
    assert!(better[0].1.why.contains("HD (Radarr)") && better[0].1.why.contains("HDTV-720p"), "{better:?}");

    // The same on the real database, as the takeover will do it.
    let services = w.services();
    let source = ar_sources::Connections::new(w.db.clone()).get(w.radarr).unwrap();
    let (rules, titles) = source.client().unwrap().rules().await.unwrap();
    let app = AppRead { id: w.radarr, kind: AppKind::Radarr, name: "Radarr".into(), rules, titles, let_go: vec![] };
    let scope = Scope::of(&w.db).unwrap();
    take_over(&services, &scope, std::slice::from_ref(&app), &Choices::new(), w.sam, Stage::All).unwrap();
    let after = w.catalog.quality_profiles().unwrap();
    let kept: Vec<Value> = after
        .iter()
        .filter(|p| p.name != "HD (Radarr)")
        .map(|p| {
            let mut p = serde_json::to_value(p).unwrap();
            p["titleCount"] = json!(0);
            p
        })
        .collect();
    assert_eq!(json!(kept), before);
    assert_eq!(library(&w, "Films").quality_profile_id, films.quality_profile_id);
    let new = after.iter().find(|p| p.name == "HD (Radarr)").unwrap();
    assert_eq!(new.qualities, ["Bluray-1080p", "WEB-1080p", "HDTV-720p"]);
    assert_eq!(new.cutoff.as_deref(), Some("WEB-1080p"));
    assert_eq!(new.format_scores.values().copied().collect::<Vec<_>>(), [50]);
    assert_eq!(w.title("Invented Film").quality_profile_id, Some(new.id));
    assert_eq!(w.title("Invented Show").quality_profile_id, Some(library(&w, "Shows").quality_profile_id));
    // Once more makes no second one, and then it is the same rule.
    let over = take_over(&services, &scope, &[app], &Choices::new(), w.sam, Stage::All).unwrap();
    assert_eq!(w.catalog.quality_profiles().unwrap().len(), after.len());
    assert_eq!(over.rules.iter().find(|r| r.key == key).unwrap().verdict, "same");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_taken_over_is_named() {
    let w = world().await;
    w.import().await;
    let mut profile = app_profile(7, "Mine", &["Bluray-1080p", "Strange-900p"], "Bluray-1080p");
    profile["language"] = json!({"id": 1, "name": "Klingon"});
    profile["minFormatScore"] = json!(10);
    profile["formatItems"] = json!([{"format": 3, "name": "Freeleech", "score": 50}]);
    says(
        &w,
        "radarr",
        "customformat",
        json!([{"id": 3, "name": "Freeleech", "specifications": [{"implementation": "IndexerFlagSpecification",
            "negate": false, "required": false, "fields": [{"name": "value", "value": 1}]}]}]),
    );
    says(&w, "radarr", "qualityprofile", json!([profile]));
    says(&w, "radarr", "tag", json!([{"id": 1, "label": "attic"}]));
    says(
        &w,
        "radarr",
        "qualitydefinition",
        json!([{"quality": {"name": "Bluray-1080p"}, "minSize": 5, "maxSize": 100}]),
    );
    uses_profile(&w, 7);
    w.fake.apps.lock().unwrap().radarr[0]["tags"] = json!([1]);
    let (_, summary) = w.list(&[]).await;
    let mine = rule(&summary, &format!("profile:{}:7", w.radarr));
    for what in ["Strange-900p", "Klingon", "Freeleech", "indexer flag", "10 points"] {
        assert!(mine.notes.iter().any(|note| note.contains(what)), "{what}: {:?}", mine.notes);
    }
    // Nothing would ever have the points, so ours is chosen beforehand.
    assert_eq!(mine.chosen, Some(Side::Ours));
    let tags = rule(&summary, &format!("tags:{}", w.radarr));
    assert_eq!((tags.verdict.as_str(), tags.theirs.as_deref(), &tags.ours), ("absent", Some("attic"), &None));
    assert!(rule(&summary, &format!("size-limits:{}", w.radarr)).theirs.as_ref().unwrap().contains("100 MB a minute"));
    assert_eq!(rule(&summary, &format!("root-folder:{}", w.radarr)).ours.as_deref(), Some("The library Films"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_of_alphareign_keeps_its_rules() {
    let w = world().await;
    w.import().await;
    // One episode came with the import; the show itself was here before.
    let (show, second) = (w.find("Invented Show").unwrap(), w.item("Invented Show", Some((1, 2))));
    w.db.write().execute("DELETE FROM hands_off_title WHERE title_id = ?1", [show]).unwrap();
    w.db.write().execute("INSERT INTO hands_off_item (item_id, at) VALUES (?1, 1)", [second]).unwrap();
    says(&w, "sonarr", "qualityprofile", json!([app_profile(4, "TV", &["Bluray-1080p"], "Bluray-1080p")]));
    {
        let mut apps = w.fake.apps.lock().unwrap();
        apps.sonarr[0]["qualityProfileId"] = json!(4);
        apps.sonarr[0]["seasons"] =
            json!([{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": true}]);
    }
    let (list, summary) = w.list(&[]).await;
    assert!(!summary.rules.iter().any(|r| r.key.starts_with("profile:") || r.key == format!("wanted:{}", w.sonarr)));
    assert!(w.files_of(&list, What::Fetched).iter().all(|(title, _)| title.starts_with("Waiting Film")));
    // The list is about the one file that came.
    let all = Lists::new(w.db.clone()).files(list.id, show, None).unwrap();
    assert!(all.iter().all(|f| f.label == "S01E02"), "{all:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_what_the_old_app_waits_for_is_fetched() {
    let w = world().await;
    w.import().await;
    {
        let mut apps = w.fake.apps.lock().unwrap();
        apps.sonarr[0]["seasons"] =
            json!([{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": false}]);
    }
    let (list, summary) = w.list(&[]).await;
    // Of season 1 the third episode is missing. Season 2 nobody waits for.
    assert_eq!(
        labels(&w.files_of(&list, What::Fetched)),
        ["Waiting Film (2020)", "Invented Show (2015) S01E03 Part 3"]
    );
    assert!(rule(&summary, &format!("wanted:{}", w.radarr)).theirs.as_ref().unwrap().starts_with("3 of 3 titles"));
    let (list, _) = w.list(&[(&format!("wanted:{}", w.sonarr), Side::Ours)]).await;
    assert_eq!(labels(&w.files_of(&list, What::Fetched)), ["Waiting Film (2020)"]);
    {
        let mut apps = w.fake.apps.lock().unwrap();
        // Radarr does not wait for it any more, and has the film somewhere else.
        apps.sonarr[0]["monitored"] = json!(false);
        apps.radarr[2] = radarr_movie(103, "Waiting Film", Some("Waiting Film (2020)/film.mkv"));
    }
    // As if this was the first time they were asked.
    w.db.write().execute_batch("DELETE FROM takeover_app").unwrap();
    let (list, summary) = w.list(&[]).await;
    assert!(w.files_of(&list, What::Fetched).is_empty());
    let radarr = rule(&summary, &format!("wanted:{}", w.radarr));
    assert!(radarr.notes.iter().any(|n| n.contains("1 title not asked for")), "{:?}", radarr.notes);
    assert_eq!(rule(&summary, &format!("wanted:{}", w.sonarr)).chosen, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_is_taken_is_held_back() {
    let w = world().await;
    w.import().await;
    quality(&w, "Made Up Film", "WEB-1080p");
    // Something else has that name already.
    w.file("Films/Made Up Film (2005)/Made Up Film (2005) WEB-1080p.mkv", 1);
    let (list, _) = w.list(&[]).await;
    assert!(!labels(&w.files_of(&list, What::Renamed)).contains(&"Made Up Film (2005)".to_string()));
    let stays = w.files_of(&list, What::Stays);
    assert_eq!(labels(&stays), ["Made Up Film (2005)"]);
    assert!(stays[0].1.why.contains("there already"), "{stays:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_not_read_yet_are_named() {
    let w = world().await;
    w.import().await;
    let (_, summary) = w.list(&[]).await;
    assert!(
        summary.warnings.iter().any(|text| text.starts_with("4 files have not been read yet")),
        "{:?}",
        summary.warnings
    );
    // A library that converts cannot tell for such a file, and says so.
    let convert = json!({"video": "h265", "max_height": 0, "maxHeight": 0, "audio": "keep", "container": "mkv", "quality": "medium"});
    w.db.write().execute("UPDATE library SET convert = ?1 WHERE folder = 'Films'", [convert.to_string()]).unwrap();
    w.db.write().execute("UPDATE media_file SET media_info = NULL", []).unwrap();
    let (list, _) = w.list(&[]).await;
    let converted = w.files_of(&list, What::Converted);
    assert_eq!(converted.len(), 2);
    assert!(converted[0].1.why.contains("Nobody has read this one yet"));
}

#[tokio::test(flavor = "multi_thread")]
async fn many_better_files_are_shown_as_nights() {
    let w = world().await;
    w.import().await;
    quality(&w, "Invented Film", "SDTV");
    quality(&w, "Made Up Film", "SDTV");
    quality(&w, "Invented Show", "SDTV");
    w.db.write().execute("UPDATE quality_profile SET upgrades_allowed = 1", []).unwrap();
    w.settings.set("nightly.most_files", json!(3)).unwrap();
    let (_, summary) = w.list(&[]).await;
    assert_eq!((summary.search.files, summary.search.at_night, summary.search.nights), (4, true, None), "no indexer");
    w.db.write()
        .execute(
            "INSERT INTO indexer (name, kind, url, api_key, enabled, created_at) VALUES ('Made up', 'newznab', 'http://127.0.0.1:1', 'x', 1, 1)",
            [],
        )
        .unwrap();
    let (_, summary) = w.list(&[]).await;
    assert_eq!((summary.search.most_files, summary.search.nights), (3, Some(2)));
    // An indexer that may be asked little makes it longer.
    w.db.write().execute("UPDATE indexer SET daily_limit = 2", []).unwrap();
    let (_, summary) = w.list(&[]).await;
    assert_eq!((summary.search.most_calls, summary.search.nights), (1, Some(4)));
    // Without the search at night it goes on by day.
    w.settings.set("nightly.enabled", json!(false)).unwrap();
    let (_, summary) = w.list(&[]).await;
    assert_eq!((summary.search.at_night, summary.search.nights), (false, Some(1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_warns_while_the_old_app_is_at_work() {
    let w = world().await;
    w.import().await;
    let warns = |summary: &Summary, app: &str| {
        summary.warnings.iter().any(|text| text.starts_with(&format!("{app} still looks after")))
    };
    let (_, summary) = w.list(&[]).await;
    assert!(warns(&summary, "Radarr") && warns(&summary, "Sonarr"), "{:?}", summary.warnings);
    for film in &mut w.fake.apps.lock().unwrap().radarr {
        film["monitored"] = json!(false);
    }
    let (_, summary) = w.list(&[]).await;
    assert!(!warns(&summary, "Radarr") && warns(&summary, "Sonarr"), "{:?}", summary.warnings);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_monitored_is_remembered() {
    let w = world().await;
    w.import().await;
    w.fake.apps.lock().unwrap().sonarr[0]["seasons"] =
        json!([{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": false}]);
    let asked = ["Waiting Film (2020)", "Invented Show (2015) S01E03 Part 3"];
    let (list, _) = w.list(&[]).await;
    assert_eq!(labels(&w.files_of(&list, What::Fetched)), asked);
    {
        // Somebody does what the page says: nothing is monitored any more, and one title is taken out altogether.
        let mut apps = w.fake.apps.lock().unwrap();
        for title in apps.radarr.iter_mut() {
            title["monitored"] = json!(false);
        }
        apps.radarr.remove(2);
        apps.sonarr[0]["monitored"] = json!(false);
        apps.sonarr[0]["seasons"] = json!([{"seasonNumber": 1, "monitored": false}]);
    }
    for _ in 0..2 {
        let (list, summary) = w.list(&[]).await;
        assert_eq!(labels(&w.files_of(&list, What::Fetched)), asked);
        assert!(!summary.warnings.iter().any(|text| text.contains("still looks after")), "{:?}", summary.warnings);
        let radarr = rule(&summary, &format!("wanted:{}", w.radarr));
        assert!(radarr.notes.iter().any(|n| n.contains("looks after 3 of them no more")), "{:?}", radarr.notes);
    }
    // Also when it is switched off, which the list says.
    w.fake.apps.lock().unwrap().down.insert("radarr");
    let (list, summary) = w.list(&[]).await;
    assert_eq!(labels(&w.files_of(&list, What::Fetched)), asked);
    assert!(summary.warnings.iter().any(|text| text.starts_with("Radarr does not answer")), "{:?}", summary.warnings);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_does_not_answer_is_named() {
    let w = world().await;
    w.import().await;
    w.fake.apps.lock().unwrap().down.insert("radarr");
    let (list, summary) = w.list(&[]).await;
    assert!(summary.warnings.iter().any(|text| text.starts_with("Radarr did not say its rules")));
    assert!(!summary.rules.iter().any(|r| r.key == format!("wanted:{}", w.radarr)));
    assert!(w.files_of(&list, What::Fetched).is_empty());
    assert_eq!(summary.files.files, 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn later_the_list_is_only_for_looking() {
    let w = world().await;
    w.import().await;
    w.db.write().execute_batch("DELETE FROM hands_off_title; DELETE FROM hands_off_item").unwrap();
    w.fake.seen.lock().unwrap().clear();
    let (list, summary) = w.list(&[]).await;
    assert!(summary.only_looking);
    assert_eq!(summary.files.files, 4);
    assert!(summary.rules.iter().all(|r| r.chosen.is_none()));
    assert!(w.fake.seen.lock().unwrap().is_empty(), "the old apps are not asked any more");
    // Nobody asked for the film Radarr waited for.
    assert!(w.files_of(&list, What::Fetched).is_empty());
    assert_eq!(w.files_of(&list, What::Renamed).len(), 2);
    assert!(rule(&summary, "names").notes[0].contains("only when somebody asks"));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_list_is_made_at_a_time_and_can_be_stopped() {
    let w = world().await;
    w.import().await;
    let (first, _) = w.list(&[]).await;
    let lists = Lists::new(w.db.clone());
    let second = lists.begin(w.sam, &Choices::new()).unwrap();
    assert!(matches!(lists.begin(w.sam, &Choices::new()), Err(TakeoverError::Invalid(_))));
    // The one before can still be looked at, also when the new one was stopped.
    assert_eq!(lists.all().unwrap().len(), 2);
    assert_eq!(lists.stop(second.id).unwrap().state, "failed");
    let maker = ListMaker::new(w.db.clone(), &data_dir(&w), &w.root);
    assert_eq!(maker.work(second.id).await.unwrap().state, "failed");
    assert!(!lists.titles(first.id, None, 0, 10).unwrap().is_empty());
    // Titles come page by page.
    let page = lists.titles(first.id, None, 0, 2).unwrap();
    let next = lists.titles(first.id, None, page[1].place, 2).unwrap();
    assert_eq!((page.len(), next.len()), (2, 2));
    assert!(next[0].title != page[1].title);
}

/// How long a list takes for a library of ten thousand files, and that it stays complete. Run by hand, in a release
/// build: `cargo test --release -p ar-takeover --test list -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes long; for measuring"]
async fn a_library_of_ten_thousand_files() {
    const FILMS: i64 = 1000;
    const SHOWS: i64 = 450;
    let w = world().await;
    let films = w.catalog.create_library("Films", "movie", "keep", 1).unwrap();
    let shows = w.catalog.create_library("Shows", "series", "jit", 1).unwrap();
    let stream = |kind: &str, language: &str| ar_stream::facts::Stream {
        kind: kind.into(),
        codec: if kind == "video" { "h264" } else { "aac" }.into(),
        language: Some(language.into()),
        ..Default::default()
    };
    let facts = ar_stream::facts::MediaFacts {
        container: "matroska,webm".into(),
        duration: 1300.0,
        streams: std::iter::once(stream("video", "und"))
            .chain((0..3).map(|_| stream("audio", "jpn")))
            .chain((0..12).map(|_| stream("subtitle", "eng")))
            .collect(),
        ..Default::default()
    };
    let facts = serde_json::to_string(&facts).unwrap();
    let qualities = ["Bluray-1080p", "WEB-1080p", "HDTV-720p", "SDTV"];
    let (mut radarr, mut sonarr) = (Vec::new(), Vec::new());
    {
        let mut conn = w.db.write();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "UPDATE library SET preferences = ?1 WHERE id = ?2",
            params![json!([ar_catalog::DUAL_AUDIO]).to_string(), shows.id],
        )
        .unwrap();
        tx.execute(
            "UPDATE library SET convert = '{\"video\":\"h265\",\"max_height\":0,\"audio\":\"keep\",\"container\":\"mkv\",\"quality\":\"medium\"}' WHERE id = ?1",
            [films.id],
        )
        .unwrap();
        let title = |id: i64, kind: &str, library: i64, name: &str| {
            tx.execute(
                "INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at, original_language) VALUES (?1, ?2, ?3, ?4, ?4, 2001, 1, 'ja')",
                params![id, kind, library, name],
            )
            .unwrap();
            let source = if kind == "movie" { "tmdb_movie" } else { "tvdb" };
            tx.execute(
                "INSERT INTO external_id (title_id, source, value) VALUES (?1, ?2, ?3)",
                params![id, source, (id + 50_000).to_string()],
            )
            .unwrap();
            tx.execute("INSERT INTO hands_off_title (title_id, at) VALUES (?1, 1)", [id]).unwrap();
        };
        let file = |title: i64, library: i64, episode: Option<(i64, i64)>, path: String, n: i64| {
            tx.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at)
                 VALUES (?1, ?2, ?3, ?4, 'A name of some length', '2001-02-03', 'on_disk', 1)",
                params![title, if episode.is_some() { "episode" } else { "movie" }, episode.map(|e| e.0), episode.map(|e| e.1)],
            )
            .unwrap();
            let item = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, media_info, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, '{\"videoCodec\":\"h264\",\"height\":1080,\"audioCodec\":\"aac\"}', 1)",
                params![item, library, path, 1_000_000_000 + n, qualities[n as usize % 4], format!("Made.Up.{n}.1080p.WEB.H264-ONE")],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO media_facts (media_file_id, size_bytes, modified_at, read_at, facts) VALUES (?1, ?2, 1, 1, ?3)",
                params![tx.last_insert_rowid(), 1_000_000_000 + n, facts],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO watch_state (user_id, item_id, played_at, history_at) VALUES (?1, ?2, 5, 6)",
                params![w.sam, item],
            )
            .unwrap();
        };
        for n in 1..=FILMS {
            let name = format!("Made Up Film {n:04}");
            title(n, "movie", films.id, &name);
            file(n, films.id, None, format!("{name}/made.up.film.{n}.mkv"), n);
            radarr.push(json!({"id": n, "title": name, "tmdbId": n + 50_000, "monitored": true, "hasFile": true,
                               "rootFolderPath": "/movies", "qualityProfileId": 7}));
        }
        for show in 1..=SHOWS {
            let (id, name) = (FILMS + show, format!("Made Up Show {show:03}"));
            title(id, "series", shows.id, &name);
            for n in 0..20 {
                let (season, number) = (n / 10 + 1, n % 10 + 1);
                let path = format!("{name}/Season {season:02}/made.up.show.{show}.s{season:02}e{number:02}.mkv");
                file(id, shows.id, Some((season, number)), path, show * 20 + n);
            }
            sonarr.push(
                json!({"id": show, "title": name, "tvdbId": id + 50_000, "seriesType": "standard", "monitored": true,
                "rootFolderPath": "/tv", "qualityProfileId": 4, "statistics": {"episodeFileCount": 20},
                "seasons": [{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": true}]}),
            );
        }
        tx.commit().unwrap();
    }
    for n in 1..=FILMS {
        w.file(&format!("Films/Made Up Film {n:04}/made.up.film.{n}.mkv"), 0);
    }
    {
        let mut apps = w.fake.apps.lock().unwrap();
        (apps.radarr, apps.sonarr) = (radarr, sonarr);
    }
    let best = ["Bluray-1080p", "WEBDL-1080p", "HDTV-720p", "SDTV"];
    says(&w, "radarr", "qualityprofile", json!([app_profile(7, "HD", &best, "WEBDL-1080p")]));
    says(&w, "sonarr", "qualityprofile", json!([app_profile(4, "TV", &best, "WEBDL-1080p")]));
    let begun = std::time::Instant::now();
    let (list, summary) = w.list(&[]).await;
    println!("the list of {} files took {:.1} s", summary.files.files, begun.elapsed().as_secs_f64());
    println!("{:?}\n{:?}", summary.counts, summary.search);
    assert_eq!(summary.files.files as i64, FILMS + SHOWS * 20);
    let begun = std::time::Instant::now();
    let lists = Lists::new(w.db.clone());
    let (mut after, mut titles) = (0, 0);
    loop {
        let page = lists.titles(list.id, None, after, 100).unwrap();
        let Some(last) = page.last() else { break };
        (after, titles) = (last.place, titles + page.len() as i64);
    }
    println!("all {titles} titles in pages of 100 took {:.2} s", begun.elapsed().as_secs_f64());
    assert_eq!(titles, FILMS + SHOWS);
}
