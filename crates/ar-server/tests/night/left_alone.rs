//! What came by the import from Plex, Sonarr and Radarr is left alone until its takeover (docs/takeover.md, part 1):
//! nothing is fetched for it, and no file takes the place of its own.

use super::night::{DUAL, same};
use super::*;

impl World {
    fn leave_alone(&self, title: i64) {
        self.run(&format!("INSERT INTO hands_off_title (title_id, at) VALUES ({title}, 1)"));
    }

    fn take_over(&self) {
        self.run("DELETE FROM hands_off_title; DELETE FROM hands_off_item; DELETE FROM hands_off_library");
    }

    /// What becomes of a download whose file was read to its end.
    async fn brought(&self, download: i64) -> Result<(), ImportError> {
        let folder = self.state.usenet.folder_of(download).unwrap().unwrap();
        match self.importer.import_download(download, &folder).await {
            Err(ImportError::NotProven(files)) => {
                self.state.file_rules.prove(download, &files, None).await.unwrap();
                self.importer.import_download(download, &folder).await.map(|_| ())
            }
            other => other.map(|_| ()),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_search_and_no_release_is_taken_for_it() {
    let w = World::new().await;
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.H.265-ONE", "Made.Up.Film.2020.1080p.WEB-DL.H.265-TWO"]);
    w.state.indexers.search_item_with(1, 0, true).await.unwrap();
    assert_eq!(w.number("SELECT count(*) FROM download"), 1);
    let other = w.number("SELECT id FROM release WHERE grabbed_at IS NULL");
    w.run("DELETE FROM download; UPDATE release SET grabbed_at = NULL; UPDATE item SET state = 'wanted'");

    w.leave_alone(1);
    for by_hand in [false, true] {
        w.state.indexers.search_item_with(1, 0, by_hand).await.unwrap();
    }
    assert!(w.state.indexers.grab_release(other).unwrap_err().to_string().contains("left alone until its takeover"));
    assert_eq!(w.state.indexers.poll_feeds(&[1]).await.unwrap().grabbed, 0);
    assert_eq!(w.number("SELECT count(*) FROM download"), 0);
    assert_eq!(w.text("SELECT state FROM item WHERE id = 1"), "wanted");

    w.take_over();
    w.state.indexers.grab_release(other).unwrap();
    assert_eq!(w.number("SELECT count(*) FROM download"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_season_pack_does_not_bring_it_along() {
    let w = World::new().await;
    w.series(&[]).await;
    w.run(
        "UPDATE item SET state = 'wanted' WHERE title_id = 2; INSERT INTO hands_off_item (item_id, at) VALUES (12, 1)",
    );
    w.has(&["Made.Up.Show.S01.1080p.WEB-DL.H.265-PACK"]);
    w.state.indexers.search_item_with(11, 0, true).await.unwrap();
    assert_eq!(w.number("SELECT count(*) FROM download"), 1);
    assert_eq!(w.text("SELECT state FROM item WHERE id = 12"), "wanted");
    assert_eq!(w.number("SELECT count(*) FROM item WHERE title_id = 2 AND state = 'downloading'"), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_night_passes_over_it() {
    let w = World::new().await;
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.H.265-ONE"]);
    // Missing.
    w.leave_alone(1);
    assert_eq!(w.night().await, []);
    w.take_over();
    assert_eq!(w.night().await[0].1, "coming");

    if !have_tools() {
        return;
    }
    // Without the dub, below the best quality, and by another group than the one wished for.
    let w = World::new().await;
    w.japanese().await;
    w.has(&[DUAL, "Made.Up.Film.2020.2160p.BluRay.Dual-Audio.H.265-NEW"]);
    w.leave_alone(1);
    assert_eq!(w.night().await, []);
    assert_eq!(w.state.file_rules.files_without_dub().unwrap(), Vec::<i64>::new());
    assert_eq!(w.number("SELECT count(*) FROM download WHERE state != 'imported'"), 0);
    w.take_over();
    assert_eq!(w.night().await[0].1, "coming");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_download_takes_the_place_of_its_file() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let download = w.taken(DUAL).await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    w.leave_alone(1);
    assert!(w.brought(download).await.is_err());
    assert!(same(&w.there(), &there));
    assert!(w.films().1.is_empty(), "nothing was set aside either");
    w.take_over();
    w.brought(download).await.unwrap();
    assert!(same(&w.there(), &dub));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_file_is_never_written_over() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let film = film(&w, "plain", "1920x1080", "x");
    // Where the film's own file will go lies one that no app could name.
    let root = w.state.catalog.library_path(&w.state.catalog.library(1).unwrap());
    w.first(&film).await;
    let place = w.films().0.remove(0);
    assert!(place.starts_with(&root));
    w.run("DELETE FROM media_file; UPDATE item SET state = 'downloading'; INSERT INTO hands_off_library (library_id, at) VALUES (1, 1)");
    std::fs::write(&place, "somebody's own film").unwrap();
    let download = w.download(FIRST, "");
    w.arrived(download, &film);
    let why = w.brought(download).await.unwrap_err().to_string();
    assert!(why.contains("AlphaReign does not know that file; it stays"), "{why}");
    assert_eq!(std::fs::read(&place).unwrap(), b"somebody's own film");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_not_converted_and_gets_no_version() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let file = w.number("SELECT id FROM media_file WHERE deleted_at IS NULL");
    w.run(r#"UPDATE library SET convert = '{"video":"h264","maxHeight":480,"audio":"keep","container":"mkv","quality":"small"}'"#);
    w.run("UPDATE media_file SET converted_at = NULL");
    assert_eq!(w.importer.items_to_convert(9).unwrap(), [1]);
    let profile = w.state.streaming.conversion_profiles().unwrap()[0].id;
    let versions = "SELECT count(*) FROM media_version";

    w.leave_alone(1);
    assert!(w.importer.items_to_convert(9).unwrap().is_empty());
    assert!(w.importer.convert_item(1).await.unwrap().contains("left alone until its takeover"));
    w.state.settings.set("streaming.sdr_versions", json!(true)).unwrap();
    w.state.streaming.want_in_sdr(file).unwrap();
    assert!(w.state.streaming.make_for_rule(file, profile).is_err());
    w.state.streaming.look_at_versions().unwrap();
    assert_eq!(w.number(versions), 0);
    assert!(same(&w.there(), &there));

    w.take_over();
    w.state.streaming.make_for_rule(file, profile).unwrap();
    assert_eq!(w.number(versions), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn file_rules_pass_over_it() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let rules = &w.state.file_rules;
    w.has(&["Made.Up.Film.2020.2160p.WEB-DL.H.265-TWO"]);
    let file = w.first(&film(&w, "vision", "3840x2160", VISION_5)).await;
    w.state.streaming.read_facts(file, false).await.unwrap();
    w.leave_alone(1);
    w.switch(RULE, true, "replace").await;
    assert!(rules.count().unwrap().iter().all(|found| found.files == 0));
    assert_eq!(rules.start_existing(RULE).unwrap(), 0);
    rules.work().await.unwrap();
    assert!(w.case().is_none());
    assert!(w.state.indexers.blocklist(10).unwrap().is_empty());
    w.take_over();
    assert_eq!(rules.start_existing(RULE).unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_kept_file_takes_its_place() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    let download = w.taken(DUAL).await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    w.import(download).await.unwrap();
    let kept = w.importer.kept_files(Some(1)).unwrap().remove(0).media_file_id;
    w.leave_alone(1);
    assert!(w.importer.put_back_kept(kept).is_err());
    assert!(same(&w.there(), &dub));
    w.take_over();
    w.importer.put_back_kept(kept).unwrap();
    assert!(same(&w.there(), &there));
}

impl World {
    /// As after a Go that carried out the title (docs/takeover.md, part 3).
    fn went(&self, title: i64) {
        self.take_over();
        self.run(&format!(
            "INSERT INTO takeover_list (id, user_id, state, choices, created_at) VALUES (1, 1, 'ready', '{{}}', 1);
             INSERT INTO takeover_go (id, list_id, user_id, state, created_at) VALUES (1, 1, 1, 'done', unixepoch());
             INSERT INTO takeover_go_title (go_id, title_id, library_id, title, state, changed_at)
                 VALUES (1, {title}, 1, 'Made Up Film (2020)', 'done', unixepoch());"
        ));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_passes_the_checks_of_the_night() {
    if !have_tools() {
        return;
    }
    // One without the dub, whatever its name says, and one that is broken: the file stays.
    for cut in [false, true] {
        let w = World::new().await;
        let there = w.japanese().await;
        w.leave_alone(1);
        w.went(1);
        let plain = film(&w, "plain", "1920x1080", "x");
        let wrong = if cut { broken(&spoken(&plain, &["jpn", "eng"])) } else { spoken(&plain, &["jpn", "ger"]) };
        let download = w.taken(DUAL).await;
        w.arrived(download, &wrong);
        w.import(download).await.unwrap_err();
        assert!(same(&w.there(), &there));
    }
    let w = World::new().await;
    w.japanese().await;
    w.leave_alone(1);
    w.went(1);
    let plain = film(&w, "plain", "1920x1080", "x");
    let download = w.taken(DUAL).await;
    let dub = spoken(&plain, &["jpn", "eng"]);
    w.arrived(download, &dub);
    w.import(download).await.unwrap();
    assert!(same(&w.there(), &dub));
    let kept = w.importer.kept_files(Some(1)).unwrap();
    assert_eq!((kept.len(), kept[0].until), (1, None), "it stays until the takeover is done");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_converted_file_of_the_takeover_keeps_its_original() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.japanese().await;
    w.leave_alone(1);
    w.went(1);
    w.run(r#"UPDATE library SET convert = '{"video":"h264","maxHeight":480,"audio":"keep","container":"mp4","quality":"small"}'"#);
    w.run("UPDATE media_file SET converted_at = NULL");
    let beside = w.films().0.remove(0).with_extension("en.srt");
    std::fs::write(&beside, "words").unwrap();
    let said = w.importer.convert_item(1).await.unwrap();
    assert!(said.starts_with("converted"), "{said}");
    assert!(!same(&w.there(), &there));
    let kept = w.films().1;
    assert!(kept.iter().any(|file| same(&std::fs::read(file).unwrap(), &there)), "{kept:?}");
    assert_eq!(std::fs::read_to_string(&beside).unwrap(), "words");
    // It can be put back, and is not converted again.
    let old = w.importer.kept_files(Some(1)).unwrap();
    assert!(old.len() == 1 && !old[0].newer, "{old:?}");
    w.importer.put_back_kept(old[0].media_file_id).unwrap();
    assert!(same(&w.there(), &there));
    assert_eq!(std::fs::read_to_string(&beside).unwrap(), "words");
    assert!(w.importer.items_to_convert(9).unwrap().is_empty());

    // Where another file has the name that the converted one would get, nothing is done.
    w.run(r#"UPDATE library SET convert = '{"video":"h264","maxHeight":480,"audio":"keep","container":"mkv","quality":"small"}'"#);
    w.run("UPDATE media_file SET converted_at = NULL");
    let taken = beside.with_extension("").with_extension("mkv");
    std::fs::write(&taken, "somebody's own").unwrap();
    let said = w.importer.convert_item(1).await.unwrap();
    assert!(said.contains("left as it is"), "{said}");
    assert_eq!(std::fs::read(&taken).unwrap(), b"somebody's own");
    assert!(w.importer.kept_files(Some(1)).unwrap().iter().all(|kept| kept.newer));
}

#[tokio::test(flavor = "multi_thread")]
async fn kept_files_of_the_takeover_outlive_it() {
    use ar_db::hands_off::{Keeps, keeps_replaced};
    let w = World::new().await;
    assert_eq!(keeps_replaced(&w.state.db, 1).unwrap(), Keeps::Days);
    w.went(1);
    assert_eq!(keeps_replaced(&w.state.db, 1).unwrap(), Keeps::UntilDone);
    assert_eq!(keeps_replaced(&w.state.db, 2).unwrap(), Keeps::Days, "another library");
    let now = ar_db::now();
    w.run(&format!("INSERT INTO takeover_done (at, report) VALUES ({now}, '{{}}'), ({}, '{{}}')", now + 500));
    assert_eq!(keeps_replaced(&w.state.db, 1).unwrap(), Keeps::DoneSince(now));
    // Something more came over later.
    w.run(&format!(
        "INSERT INTO takeover_go (id, list_id, user_id, state, created_at) VALUES (2, 1, 1, 'going', {});
         INSERT INTO takeover_go_title (go_id, title_id, library_id, title, state, changed_at) VALUES (2, 2, 1, 'x', 'waits', 1)",
        now + 1000
    ));
    assert_eq!(keeps_replaced(&w.state.db, 1).unwrap(), Keeps::UntilDone);
}
