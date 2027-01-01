//! The search of the night and every way it may replace a file (docs/nightly-search.md), with invented films, an
//! invented indexer and the real ffmpeg.

use std::time::{Duration, Instant};

use super::*;

/// The film of the file that is there, and a release that says it has both sounds.
const DUAL: &str = "Made.Up.Film.2020.1080p.WEB-DL.Dual-Audio.H.265-TWO";

impl World {
    /// The film is there in Japanese, and its title wants the dub.
    async fn japanese(&self) -> PathBuf {
        let there = spoken(&film(self, "plain", "1920x1080", "x"), &["jpn"]);
        self.japanese_with(&there).await;
        there
    }

    async fn japanese_with(&self, there: &Path) {
        self.run("UPDATE title SET original_language = 'ja', preferences = '[\"Dual Audio\"]' WHERE id = 1");
        let file = self.first(there).await;
        self.state.streaming.read_facts(file, true).await.unwrap();
        // The first file came by a release of 2160p by its name.
        self.run("UPDATE media_file SET quality = 'WEB-1080p'");
    }

    fn run(&self, sql: &str) {
        self.db().write().execute_batch(sql).unwrap();
    }

    fn text(&self, sql: &str) -> String {
        self.db().read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// A whole night: why each thing was looked for, what its row says, and the reason.
    async fn night(&self) -> Vec<(String, String, String)> {
        assert!(self.state.file_rules.begin_now().unwrap());
        let looked = self.state.file_rules.go_on(Instant::now() + Duration::from_secs(60)).await.unwrap();
        assert!(looked.over);
        let run = self.state.file_rules.nights().unwrap()[0].id;
        let items = self.state.file_rules.night_items(run).unwrap();
        items.into_iter().map(|i| (i.why, i.state, i.detail.unwrap_or_default())).collect()
    }

    /// The night takes this release for its dub: the download.
    async fn taken(&self, release: &str) -> i64 {
        self.has(&[release]);
        let night = self.night().await;
        assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("dub", "coming"), "{night:?}");
        let id = self.number("SELECT max(id) FROM download");
        assert_eq!(self.text("SELECT name FROM download ORDER BY id DESC LIMIT 1"), release);
        id
    }

    fn there(&self) -> Vec<u8> {
        let films = self.films().0;
        assert_eq!(films.len(), 1, "{films:?}");
        std::fs::read(&films[0]).unwrap()
    }
}

fn same(a: &[u8], b: &Path) -> bool {
    a == std::fs::read(b).unwrap()
}

/// The same film with subtitles in it.
fn subtitled(film: &Path) -> PathBuf {
    let (out, lines) = (film.with_extension("subtitled.mp4"), film.with_extension("srt"));
    std::fs::write(&lines, "1\n00:00:01,000 --> 00:00:02,000\nAn invented line.\n").unwrap();
    let run = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(film)
        .arg("-i")
        .arg(&lines)
        .args(["-map", "0", "-map", "1", "-c", "copy", "-c:s", "mov_text"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let size = std::fs::metadata(&out).unwrap().len();
    let mut file = std::fs::OpenOptions::new().append(true).open(&out).unwrap();
    std::io::Write::write_all(&mut file, &[&60_000_000u32.to_be_bytes()[..], b"free"].concat()).unwrap();
    file.set_len(size + 60_000_000).unwrap();
    std::fs::remove_file(lines).unwrap();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_file_goes_last_and_is_kept_aside() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let download = w.taken(DUAL).await;
    assert!(same(&w.there(), &there), "a search changes no file");
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);

    // Right in everything, but it was not read to its end yet.
    let folder = w.state.usenet.folder_of(download).unwrap().unwrap();
    let waits = w.importer.import_download(download, &folder).await;
    assert!(matches!(waits, Err(ImportError::NotProven(_))), "{waits:?}");
    assert!(same(&w.there(), &there));

    w.import(download).await.unwrap();
    assert!(same(&w.there(), &dub));
    let kept = w.films().1;
    assert!(kept.len() == 1 && same(&std::fs::read(&kept[0]).unwrap(), &there), "{kept:?}");
    // The file has the dub now: nothing is left to look for, whatever there is.
    let file = w.number("SELECT max(id) FROM media_file");
    w.state.streaming.read_facts(file, true).await.unwrap();
    w.run("UPDATE media_file SET quality = 'Bluray-2160p'");
    w.has(&["Made.Up.Film.2020.2160p.BluRay.Dual-Audio.H.265-NEW"]);
    assert_eq!(w.night().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_somebody_watches_is_not_replaced_until_they_stop() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let download = w.taken(DUAL).await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    let request = json!({"itemId": 1, "profile": {"containers": ["mp4"], "video": [{"codec": "h264"}],
        "audio": [{"codec": "aac"}], "subtitles": {"text": ["webvtt"]}}});
    let start = async || {
        let started = w.state.streaming.start(1, serde_json::from_value(request.clone()).unwrap(), 0).await.unwrap();
        serde_json::to_value(started).unwrap()["sessionId"].as_str().unwrap().to_string()
    };
    let session = start().await;
    // Reading it to its end stands still while somebody watches, so that is noted as done here.
    let source = w.state.usenet.folder_of(download).unwrap().unwrap().join("film.mp4");
    let proof = json!({source.to_string_lossy(): ""}).to_string();
    w.db().write().execute("UPDATE download SET proof = ?1 WHERE id = ?2", params![proof, download]).unwrap();
    assert_eq!(w.import(download).await.unwrap_err(), "somebody watches");
    assert!(same(&w.there(), &there));
    assert_eq!(w.text("SELECT state FROM download ORDER BY id DESC LIMIT 1"), "importing", "it waits");

    // So does a release a person chose by hand.
    w.run("UPDATE download SET by_hand = 1, wish = NULL WHERE wish = 'dub'");
    assert_eq!(w.import(download).await.unwrap_err(), "somebody watches");
    assert!(same(&w.there(), &there));
    w.state.streaming.end(&session);
    w.import(download).await.unwrap();
    assert!(same(&w.there(), &dub));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_everybody_has_watched_is_not_replaced() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    w.run("INSERT INTO user (id, username, role, created_at) VALUES (2, 'alex', 'user', 1)");
    w.state.lifecycle.request_title(2, false, 1).unwrap();
    w.state.lifecycle.record_watched(1, 1, now() + 5, None).unwrap();
    // One of the two is still to watch it.
    let download = w.taken(DUAL).await;
    w.arrived(download, &spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]));
    w.state.lifecycle.record_watched(2, 1, now() + 5, None).unwrap();
    assert_eq!(w.import(download).await.unwrap_err(), "not wanted");
    assert!(same(&w.there(), &there));
    w.run("UPDATE download SET state = 'cancelled'; UPDATE release SET grabbed_at = NULL");
    assert_eq!(w.night().await, [], "nor is anything looked for");
    assert_eq!(w.state.file_rules.files_without_dub().unwrap(), Vec::<i64>::new());
}

/// The night took a release; its file is not right, and the file there stays.
async fn refused(w: &World, there: &Path, release: &str, file: &Path) -> String {
    let download = w.taken(release).await;
    w.arrived(download, file);
    let why = w.import(download).await.unwrap_err();
    assert!(same(&w.there(), there), "{why}");
    assert!(w.films().1.is_empty());
    w.run("UPDATE download SET finished_at = finished_at - 7200, created_at = 1");
    why
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_that_only_says_it_has_the_dub_is_refused() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let plain = film(&w, "plain", "1920x1080", "x");
    let why = refused(&w, &there, DUAL, &spoken(&plain, &["jpn", "ger"])).await;
    assert_eq!(why, "Its sound tracks have no dub, whatever its name says.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_file_never_takes_the_place() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    let why = refused(&w, &there, DUAL, &broken(&dub)).await;
    assert!(why.starts_with("The new file is not right: "), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_original_sound_is_never_lost() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let plain = film(&w, "plain", "1920x1080", "x");
    let why = refused(&w, &there, DUAL, &spoken(&plain, &["eng"])).await;
    assert_eq!(why, "It has no sound in Japanese, which the file there has.");
    // One that says it is dubbed only is not even fetched.
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.Dubbed.H.265-ONLY"]);
    let night = w.night().await;
    assert_eq!((night[0].1.as_str(), night.len()), ("nothing", 1), "{night:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_never_loses_the_dub() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let plain = film(&w, "plain", "1920x1080", "x");
    let there = spoken(&plain, &["jpn", "eng"]);
    w.japanese_with(&there).await;
    // A better quality that does not say it has the dub is left.
    w.has(&["Made.Up.Film.2020.1080p.BluRay.H.265-UP"]);
    let night = w.night().await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("quality", "nothing"), "{night:?}");
    // One that says so and has none is refused.
    w.has(&["Made.Up.Film.2020.1080p.BluRay.Dual-Audio.H.265-LIE"]);
    let night = w.night().await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("quality", "coming"), "{night:?}");
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &spoken(&plain, &["jpn"]));
    assert_eq!(w.import(download).await.unwrap_err(), "It has no dub, and the file there has one.");
    assert!(same(&w.there(), &there));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_without_subtitles_does_not_replace_one_with() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let plain = film(&w, "plain", "1920x1080", "x");
    let there = subtitled(&spoken(&plain, &["jpn"]));
    w.japanese_with(&there).await;
    let why = refused(&w, &there, DUAL, &spoken(&plain, &["jpn", "eng"])).await;
    assert_eq!(why, "It has no subtitles, and the file there has some.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dub_is_never_below_what_the_library_allows() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    // 720p is not in the quality profile: it is not fetched.
    w.has(&["Made.Up.Film.2020.720p.WEB-DL.Dual-Audio.H.265-LOW"]);
    assert_eq!(w.night().await[0].1, "nothing");
    // One that says 1080p and is smaller is refused.
    let small = film(&w, "small", "1280x720", "x");
    let why = refused(&w, &there, DUAL, &spoken(&small, &["jpn", "eng"])).await;
    assert_eq!(why, "Its picture has 720 lines, its name says 1080.");
    // Below the file there, and still allowed: for a dub that is taken.
    w.run("UPDATE media_file SET quality = 'Bluray-1080p'");
    let download = w.taken("Made.Up.Film.2020.1080p.WEB-DL.Dual-Audio.H.265-OK").await;
    w.arrived(download, &spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]));
    w.import(download).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shorter_file_does_not_replace_a_whole_one() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let short = film_of(&w, "short", "1920x1080", "x", "5");
    let why = refused(&w, &there, DUAL, &spoken(&short, &["jpn", "eng"])).await;
    assert!(why.starts_with("It has 0:05 minutes, the file there has 0:0"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn good_enough_ends_the_search_and_stops_a_download() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let download = w.taken(DUAL).await;
    w.arrived(download, &spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]));
    w.state.file_rules.set_good_enough(1, true).unwrap();
    assert_eq!(w.import(download).await.unwrap_err(), "not wanted");
    assert!(same(&w.there(), &there));
    w.run("UPDATE download SET state = 'cancelled'");
    assert_eq!(w.night().await, []);
    w.state.file_rules.set_good_enough(1, false).unwrap();
    assert_eq!(w.night().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_item_is_not_fetched_again_and_again() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let wrong = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn"]);
    refused(&w, &there, DUAL, &wrong).await;
    // The same release again, also from another indexer and so with another id.
    let other = [("Made.Up.Film.2020.1080p.WEB-DL.H.265-NONE", "1"), (DUAL, "another-id")];
    *w.shelf.lock().unwrap() = other.iter().map(|(name, id)| (name.to_string(), id.to_string())).collect();
    assert_eq!(w.night().await[0].1, "nothing");
    assert_eq!(w.number("SELECT count(*) FROM download WHERE wish = 'dub'"), 1);

    // Three that were refused are enough.
    for group in ["B", "C"] {
        refused(&w, &there, &DUAL.replace("TWO", group), &wrong).await;
    }
    w.has(&[&DUAL.replace("TWO", "D")]);
    assert_eq!(w.night().await, []);

    // So are three downloads in 30 days, however they ended.
    w.state.indexers.unblock_by_rule(1, None).unwrap();
    w.run("UPDATE download SET created_at = unixepoch() - 86400");
    assert_eq!(w.night().await, []);
    w.run("UPDATE download SET created_at = created_at - 30 * 86400");
    assert_eq!(w.night().await[0].1, "coming");
    // And while one is on its way there is no second.
    assert_eq!(w.night().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_night_looks_for_what_is_missing_and_leaves_its_retries_alone() {
    let w = World::new().await;
    w.run(
        "UPDATE item SET state = 'unavailable', state_detail = 'The reason of before.' WHERE id = 1;
         INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
           VALUES (5, 'movie', 1, 'Another Made Up Film', 'another', 2021, 1);
         INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (5, 5, 'movie', 'not_on_disk', 1);",
    );
    let retries = "SELECT count(*) FROM job WHERE kind = 'search_item' AND state = 'queued'";
    let (queued, noted) = (w.number(retries), w.number("SELECT count(*) FROM history"));
    // One that nobody asked for is not looked for.
    let night = w.night().await;
    assert_eq!((night.len(), night[0].0.as_str(), night[0].1.as_str()), (1, "missing", "nothing"), "{night:?}");
    assert_eq!(night[0].2, "The indexers have no release for this title yet.");
    assert_eq!((w.number(retries), w.number("SELECT count(*) FROM history")), (queued, noted));
    assert_eq!(w.text("SELECT state_detail FROM item WHERE id = 1"), "The reason of before.");

    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.H.265-ONE"]);
    assert_eq!(w.night().await[0].1, "coming");
    assert_eq!(w.text("SELECT state FROM item WHERE id = 1"), "downloading");
    assert_eq!(w.night().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_night_takes_half_of_an_indexers_day_and_goes_on_where_it_stopped() {
    let w = World::new().await;
    w.run(
        "INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
           SELECT value, 'movie', 1, 'Made Up Film ' || value, 'x', 2020, 1 FROM json_each('[5,6,7]');
         INSERT INTO item (id, title_id, kind, state, state_changed_at)
           SELECT value, value, 'movie', 'wanted', 1 FROM json_each('[5,6,7]');
         UPDATE indexer SET daily_limit = 5;",
    );
    let looked = |w: &World| -> Vec<i64> {
        let run = w.state.file_rules.nights().unwrap()[0].id;
        let items = w.state.file_rules.night_items(run).unwrap();
        items.iter().filter(|i| i.state == "nothing").map(|i| i.item_id).collect()
    };
    w.night().await;
    let night = w.state.file_rules.nights().unwrap().remove(0);
    assert_eq!((night.ended.as_deref(), night.planned, night.looked), (Some("limits"), 4, 2));
    assert_eq!(looked(&w), [1, 5]);
    // The next night begins with those that were not reached.
    w.run("UPDATE indexer_query SET at = at - 90000");
    w.night().await;
    assert_eq!(looked(&w), [6, 7]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dub_in_the_newest_releases_comes_for_a_file_on_disk_also_just_in_time() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    w.state.settings.set("jit.enabled", json!(true)).unwrap();
    w.run("UPDATE library SET retention = 'jit'");
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.H.265-NONE", DUAL]);
    let lacking = w.state.file_rules.files_without_dub().unwrap();
    assert_eq!(lacking, [1]);
    let report = w.state.indexers.poll_feeds(&lacking).await.unwrap();
    assert_eq!((report.dubs, report.grabbed), (1, 0), "{report:?}");
    let download = w.number("SELECT max(id) FROM download");
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    assert!(same(&w.there(), &there));
    w.import(download).await.unwrap();
    // The old file is kept for a while here too.
    let kept = w.films().1;
    assert!(same(&w.there(), &dub) && kept.len() == 1 && same(&std::fs::read(&kept[0]).unwrap(), &there), "{kept:?}");
    // Once it is watched, nothing is looked for.
    w.run("UPDATE download SET state = 'imported'");
    w.state.lifecycle.record_watched(1, 1, now() + 5, None).unwrap();
    assert!(w.state.file_rules.files_without_dub().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_with_two_episodes_stays_for_the_other_and_one_night_has_a_limit() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let plain = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn"]);
    w.series(&[&plain, &plain, &plain]).await;
    // The first file holds episodes 1 and 2, and is named so.
    let library = w.state.catalog.library_path(&w.state.catalog.library(2).unwrap());
    let old = w.text("SELECT path FROM media_file WHERE item_id = 11");
    let both = old.replace("S01E01", "S01E01-E02");
    assert!(old != both);
    std::fs::rename(library.join(&old), library.join(&both)).unwrap();
    w.db().write().execute("UPDATE media_file SET path = ?1 WHERE item_id = 11", [both]).unwrap();
    w.run(
        "UPDATE media_file SET deleted_at = 1 WHERE item_id = 12;
         INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, added_at)
           SELECT 12, library_id, path, size_bytes, quality, release_name, added_at FROM media_file WHERE item_id = 11;
         UPDATE title SET original_language = 'ja' WHERE id = 2;
         UPDATE library SET kind = 'anime', type_settings = '{\"dualAudio\": \"require\"}' WHERE id = 2;
         UPDATE item SET state = 'not_on_disk' WHERE id = 1;",
    );
    for file in [1, 3, 4] {
        w.state.streaming.read_facts(file, true).await.unwrap();
    }
    w.state.settings.set("nightly.most_files", json!(1)).unwrap();
    w.has(
        &[1, 2, 3].map(|n| format!("Made.Up.Show.S01E0{n}.1080p.WEB-DL.Dual-Audio.H.265-TWO")).each_ref().map(|s| &**s),
    );
    let night = w.night().await;
    let states: Vec<&str> = night.iter().filter(|i| i.0 == "dub").map(|i| i.1.as_str()).collect();
    assert_eq!(states, ["coming", "skipped", "skipped"], "{night:?}");

    let (before, download) = (w.file_of(2), w.number("SELECT max(id) FROM download WHERE wish = 'dub'"));
    assert_eq!(w.number("SELECT item_id FROM download WHERE wish = 'dub'"), 11);
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    w.import(download).await.unwrap();
    assert!(same(&w.file_of(1), &dub));
    assert!(w.file_of(2) == before, "the second episode has no other file");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_whose_release_has_nothing_of_the_list_is_bettered() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let plain = film(&w, "plain", "1920x1080", "x");
    w.first(&plain).await;
    w.run("UPDATE media_file SET quality = 'WEB-1080p'; UPDATE title SET preferences = '[\"TWO\"]' WHERE id = 1");
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.H.265-THREE", "Made.Up.Film.2020.1080p.WEB-DL.H.265-TWO"]);
    // That alone is no reason unless the owner wants it.
    let night = w.night().await;
    assert!(night.iter().all(|i| i.0 == "quality" && i.1 == "nothing"), "{night:?}");
    w.state.settings.set("nightly.words", json!(true)).unwrap();
    let night = w.night().await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("words", "coming"), "{night:?}");
    // Switched off while it is on its way, it does not come in.
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &film(&w, "plain", "1920x1080", "x"));
    w.state.settings.set("nightly.words", json!(false)).unwrap();
    assert_eq!(w.import(download).await.unwrap_err(), "not wanted");
    w.state.settings.set("nightly.words", json!(true)).unwrap();
    assert!(w.text("SELECT name FROM download ORDER BY id DESC LIMIT 1").ends_with("-TWO"));
    // Without upgrades in the quality profile a preferred word is no reason.
    w.run("UPDATE download SET state = 'imported'; UPDATE quality_profile SET upgrades_allowed = 0");
    assert_eq!(w.night().await, []);
    // And with the setting off no file is looked at.
    w.run("UPDATE quality_profile SET upgrades_allowed = 1");
    w.state.settings.set("nightly.files", json!(false)).unwrap();
    assert_eq!(w.night().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_better_quality_keeps_the_old_file_for_a_while_too() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let (old, new) = (film(&w, "plain", "1920x1080", "x"), film(&w, "better", "1920x1080", "y"));
    w.first(&old).await;
    w.run("UPDATE media_file SET quality = 'WEB-1080p'");
    w.has(&["Made.Up.Film.2020.1080p.BluRay.H.265-UP"]);
    let night = w.night().await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("quality", "coming"), "{night:?}");
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &new);
    w.import(download).await.unwrap();
    let kept = w.films().1;
    assert!(same(&w.there(), &new) && kept.len() == 1, "{kept:?}");
    assert!(same(&std::fs::read(&kept[0]).unwrap(), &old));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_night_replaces_by_itself_also_files_it_did_not_fetch() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese().await;
    // As in a library that was there before AlphaReign: no download brought the file.
    w.run("DELETE FROM download");
    assert_eq!(w.number("SELECT count(*) FROM night_run"), 0);
    let download = w.taken(DUAL).await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    w.import(download).await.unwrap();
    assert!(same(&w.there(), &dub));
}

impl World {
    /// The old files of a title that can be put back, by their episodes.
    fn kept(&self, title: i64) -> Vec<ar_import::kept::KeptFile> {
        let mut kept = self.importer.kept_files(Some(title)).unwrap();
        kept.sort_by_key(|k| k.item_id);
        kept
    }

    fn put_back(&self, file: &ar_import::kept::KeptFile, whole_title: bool) -> Result<Vec<i64>, String> {
        let back = self.importer.put_back_kept(file.media_file_id).map_err(|e| e.to_string())?;
        self.state.file_rules.is_put_back(&back, whole_title.then_some(file.title_id)).unwrap();
        Ok(back.into_iter().map(|(_, item)| item).collect())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_file_is_put_back_and_the_search_for_it_ends() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    assert!(w.kept(1).is_empty());
    // It lies there with a subtitle of its own, which goes and comes with it.
    let old = w.films().0.remove(0);
    std::fs::write(old.with_extension("en.srt"), "1").unwrap();
    let download = w.taken(DUAL).await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    w.import(download).await.unwrap();

    let kept = w.kept(1);
    assert_eq!((kept.len(), kept[0].release.as_str(), kept[0].present.as_str()), (1, FIRST, DUAL));
    assert!(kept[0].until >= now() + 30 * 86_400 && kept[0].until <= now() + 31 * 86_400);
    let back = w.put_back(&kept[0], true).unwrap();
    assert_eq!(back, [1]);
    assert!(same(&w.there(), &there) && old.is_file() && old.with_extension("en.srt").is_file());
    assert_eq!(w.number("SELECT count(*) FROM media_file WHERE deleted_at IS NULL"), 1);
    assert_eq!(w.text("SELECT state FROM item WHERE id = 1"), "on_disk");
    // Nothing is looked for now, whatever there is.
    w.run("UPDATE release SET grabbed_at = NULL");
    w.has(&[DUAL, "Made.Up.Film.2020.2160p.BluRay.Dual-Audio.H.265-NEW"]);
    assert_eq!(w.night().await, []);
    assert!(w.state.file_rules.files_without_dub().unwrap().is_empty());

    // The new file is kept in turn: this can be taken back too.
    let kept = w.kept(1);
    assert_eq!((kept.len(), kept[0].release.as_str()), (1, DUAL));
    w.put_back(&kept[0], false).unwrap();
    assert!(same(&w.there(), &dub));
    assert_eq!(w.kept(1)[0].release, FIRST);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_file_is_not_put_back_while_somebody_watches_or_when_it_is_gone() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese().await;
    let download = w.taken(DUAL).await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    w.import(download).await.unwrap();
    let kept = w.kept(1).remove(0);

    let request = json!({"itemId": 1, "profile": {"containers": ["mp4"], "video": [{"codec": "h264"}],
        "audio": [{"codec": "aac"}], "subtitles": {"text": ["webvtt"]}}});
    let started = w.state.streaming.start(1, serde_json::from_value(request).unwrap(), 0).await.unwrap();
    let session = serde_json::to_value(started).unwrap()["sessionId"].as_str().unwrap().to_string();
    assert!(w.put_back(&kept, true).unwrap_err().contains("watching"));
    assert!(same(&w.there(), &dub));
    w.state.streaming.end(&session);

    // Something else is at its old place.
    let old = w.text("SELECT path FROM media_file WHERE kept_path IS NOT NULL");
    let place = w.state.catalog.library_path(&w.state.catalog.library(1).unwrap()).join(&old);
    if !place.exists() {
        std::fs::write(&place, "not ours").unwrap();
        assert!(w.put_back(&kept, true).unwrap_err().starts_with("Another file is where it was"));
        std::fs::remove_file(&place).unwrap();
    }

    // The disk was full, and it went before its time.
    std::fs::remove_file(&w.films().1[0]).unwrap();
    assert!(w.kept(1).is_empty());
    assert_eq!(w.put_back(&kept, true).unwrap_err(), "The old file is not kept any more.");
    assert!(same(&w.there(), &dub));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_is_put_back_with_all_its_episodes() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let (plain, new) = (film(&w, "plain", "1920x1080", "x"), film(&w, "new", "1920x1080", "y"));
    w.series(&[&plain, &plain, &plain]).await;
    // A season pack of a better quality, taken for the fourth episode, also replaces the others.
    let pack = async |missing: i64| {
        w.state.lifecycle.transition(10 + missing, ItemState::Wanted, None).unwrap();
        w.state.lifecycle.transition(10 + missing, ItemState::Downloading, None).unwrap();
        let download = w.download("Made.Up.Show.S01.1080p.BluRay.H.265-PACK", "");
        w.run(&format!("UPDATE download SET item_id = {} WHERE id = {download}", 10 + missing));
        let own = format!("S01E0{missing}");
        w.pack_arrived(download, &[("S01E01", &new), ("S01E02", &new), ("S01E03", &new), (&own, &new)]);
        w.import(download).await.unwrap();
    };
    pack(4).await;
    let kept = w.kept(2);
    assert_eq!(kept.iter().map(|k| k.episode.unwrap()).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(w.importer.kept_files(None).unwrap().len() == 3 && w.kept(1).is_empty());

    // One episode alone, which ends the search for that one.
    w.put_back(&kept[1], false).unwrap();
    assert!(same(&w.file_of(2), &plain) && same(&w.file_of(1), &new));
    let enough = "SELECT group_concat(id) FROM (SELECT id FROM item WHERE good_enough = 1 ORDER BY id)";
    assert_eq!(w.text(enough), "12");
    // Another pack for what is missing leaves it alone, though the quality is better.
    pack(5).await;
    assert!(same(&w.file_of(2), &plain) && same(&w.file_of(5), &new));

    // The rest of the title. What is missing is still looked for.
    for file in w.kept(2).iter().filter(|k| k.item_id != 12) {
        w.put_back(file, true).unwrap();
    }
    assert!(same(&w.file_of(1), &plain) && same(&w.file_of(3), &plain));
    assert_eq!(w.text(enough), "11,12,13,14,15");
    assert_eq!(w.files_in(2).0.len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_file_of_two_episodes_comes_back_for_both() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let plain = film(&w, "plain", "1920x1080", "x");
    w.series(&[&plain, &plain]).await;
    // The first file holds both episodes.
    w.run(
        "UPDATE media_file SET deleted_at = 1 WHERE item_id = 12;
         INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, added_at)
           SELECT 12, library_id, path, size_bytes, quality, release_name, added_at FROM media_file WHERE item_id = 11;",
    );
    let new = film(&w, "new", "1920x1080", "y");
    w.state.lifecycle.transition(13, ItemState::Wanted, None).unwrap();
    w.state.lifecycle.transition(13, ItemState::Downloading, None).unwrap();
    let download = w.download("Made.Up.Show.S01.1080p.BluRay.H.265-PACK", "");
    w.run(&format!("UPDATE download SET item_id = 13 WHERE id = {download}"));
    w.pack_arrived(download, &[("S01E01", &new), ("S01E02", &new), ("S01E03", &new)]);
    w.import(download).await.unwrap();
    let kept = w.kept(2);
    assert_eq!(kept.iter().map(|k| k.item_id).collect::<Vec<_>>(), [11, 12]);
    assert_eq!(w.put_back(&kept[0], false).unwrap(), [11, 12]);
    assert!(same(&w.file_of(1), &plain) && same(&w.file_of(2), &plain));
    assert_eq!(
        w.text("SELECT group_concat(DISTINCT path) FROM media_file WHERE item_id IN (11, 12) AND deleted_at IS NULL")
            .matches("S01E01")
            .count(),
        1
    );
}
