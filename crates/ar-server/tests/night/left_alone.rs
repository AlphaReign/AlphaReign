//! What came by the import from Plex, Sonarr and Radarr is left alone until its takeover (docs/takeover.md, part 1):
//! nothing is fetched for it, and no file takes the place of its own.

use super::night::{DUAL, same};
use super::*;
use ar_import::switch::{At, Turn, Turns};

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
                self.state.file_rules.prove(download, &files).await.unwrap();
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

/// A film that was taken over, and has to be converted to this file type.
async fn to_convert(container: &str, taken_over: bool) -> (World, PathBuf) {
    let w = World::new().await;
    let there = w.japanese().await;
    if taken_over {
        w.leave_alone(1);
        w.went(1);
    }
    w.run(&format!(
        r#"UPDATE library SET convert = '{{"video":"h264","maxHeight":480,"audio":"keep","container":"{container}","quality":"small"}}'"#
    ));
    w.run("UPDATE media_file SET converted_at = NULL");
    std::fs::write(w.films().0.remove(0).with_extension("en.srt"), "words").unwrap();
    (w, there)
}

/// The steps of a switch that do not go well.
pub(super) fn goes_wrong(steps: &[(At, Turn)]) -> Turns {
    let steps = steps.to_vec();
    Arc::new(move |at| steps.iter().find(|(step, _)| *step == at).map_or(Turn::Go, |(_, turn)| *turn))
}

/// Whatever happened: the film has one file under the name the database says, nothing is half done, and the original is
/// either that file or a kept one that can be put back.
fn whole(w: &World, original: &Path, taken_over: bool, when: &str) -> bool {
    let (films, kept) = w.films();
    assert_eq!(films.len(), 1, "{when}: {films:?}");
    let root = w.state.catalog.library_path(&w.state.catalog.library(1).unwrap());
    let known = root.join(w.text("SELECT path FROM media_file WHERE deleted_at IS NULL"));
    assert_eq!(films[0], known, "{when}");
    assert_eq!(
        std::fs::metadata(&known).unwrap().len() as i64,
        w.number("SELECT size_bytes FROM media_file WHERE deleted_at IS NULL"),
        "{when}"
    );
    assert_eq!(w.number("SELECT count(*) FROM file_switch"), 0, "{when}");
    assert_eq!(std::fs::read_to_string(known.with_extension("en.srt")).unwrap(), "words", "{when}");
    let is_old = same(&std::fs::read(&known).unwrap(), original);
    let noted = w.importer.kept_files(Some(1)).unwrap();
    if is_old || !taken_over {
        assert!(kept.is_empty() && noted.is_empty(), "{when}: {kept:?}");
    } else {
        assert!(kept.iter().any(|file| same(&std::fs::read(file).unwrap(), original)), "{when}: {kept:?}");
        assert_eq!(noted.len(), 1, "{when}");
    }
    is_old
}

const STEPS: [At; 6] = [At::Written, At::Linking, At::Kept, At::Placing, At::Placed, At::OldGone];

#[tokio::test(flavor = "multi_thread")]
async fn an_original_is_back_at_once_when_its_switch_fails() {
    if !have_tools() {
        return;
    }
    for taken_over in [true, false] {
        for step in STEPS.into_iter().filter(|step| *step != At::Linking) {
            let (w, there) = to_convert("mp4", taken_over).await;
            // The disk knows no second names, so the original itself is moved aside.
            let turns = goes_wrong(&[(At::Linking, Turn::Fail), (step, Turn::Fail)]);
            let said = w.importer.clone().with_turns(turns).convert_item(1).await;
            let when = format!("{step:?} {taken_over} {said:?}");
            let is_old = whole(&w, &there, taken_over, &when);
            assert_eq!(is_old, !matches!(step, At::Placed | At::OldGone), "{when}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_settles_a_switch_that_was_killed() {
    if !have_tools() {
        return;
    }
    for (container, taken_over, link) in
        [("mp4", true, Turn::Fail), ("mp4", true, Turn::Go), ("mkv", true, Turn::Fail), ("mp4", false, Turn::Go)]
    {
        for step in STEPS {
            let (w, there) = to_convert(container, taken_over).await;
            let steps = [(step, Turn::Kill), (At::Linking, link)];
            let said = w.importer.clone().with_turns(goes_wrong(&steps)).convert_item(1).await;
            let when = format!("{container} {taken_over} {link:?} {step:?} {said:?}");
            if step == At::Linking && !taken_over {
                // There is no such step when nothing is kept.
                assert!(said.is_ok(), "{when}");
                continue;
            }
            assert!(said.is_err(), "{when}");
            assert_eq!(w.number("SELECT count(*) FROM file_switch"), 1, "{when}");
            w.importer.settle_switches().await.unwrap();
            let is_old = whole(&w, &there, taken_over, &when);
            assert_eq!(is_old, !matches!(step, At::Placed | At::OldGone), "{when}");
            // It goes on as if nothing had been.
            if is_old {
                assert!(w.importer.convert_item(1).await.unwrap().starts_with("converted"), "{when}");
                assert!(!whole(&w, &there, taken_over, &when));
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_that_was_ended_from_outside_is_begun_again_with_all_subtitles() {
    if !have_tools() {
        return;
    }
    let tools = |w: &World, path: &str| {
        w.state.streaming.settings().set("streaming.ffmpeg_path", serde_json::json!(path)).unwrap();
    };
    let marked = "SELECT count(*) FROM media_file WHERE converted_at IS NOT NULL";
    for (tool, with) in [("ffmpeg", "libx264"), ("ffprobe", "json")] {
        let (w, there) = to_convert("mp4", true).await;
        for signal in ["KILL", "TERM"] {
            tools(&w, &super::broken_off::tools_that(&w, tool, with, &format!("echo x >> $0.runs; kill -{signal} $$")));
            let said = w.importer.convert_item(1).await;
            assert!(said.is_err(), "{tool} {signal}: {said:?}");
            assert!(whole(&w, &there, true, "ended"));
            assert_eq!(w.number(marked), 0, "{tool} {signal}");
        }
        if tool == "ffmpeg" {
            let runs = std::fs::read_to_string(w.data.join("tools/ffmpeg.runs")).unwrap();
            assert_eq!(runs.lines().count(), 2, "never without the subtitles");
        }
        // The third time it is left as it is, or it would be begun for ever.
        assert!(w.importer.convert_item(1).await.is_ok());
        assert!(whole(&w, &there, true, "ended"));
        assert_eq!(w.number(marked), 1, "{tool}");

        // Ended twice only, it is converted.
        let (w, there) = to_convert("mp4", true).await;
        tools(&w, &super::broken_off::tools_that(&w, tool, with, "kill -KILL $$"));
        assert!(w.importer.convert_item(1).await.is_err());
        tools(&w, "");
        assert!(w.importer.convert_item(1).await.unwrap().starts_with("converted"));
        assert!(!whole(&w, &there, true, "converted"));
    }
    // A crash: the same once more, before anything is left out.
    let (w, _) = to_convert("mp4", true).await;
    let once = "if [ ! -e $0.ran ]; then touch $0.ran; kill -SEGV $$; fi; echo \"$*\" > $0.second";
    tools(&w, &super::broken_off::tools_that(&w, "ffmpeg", "libx264", once));
    assert!(w.importer.convert_item(1).await.unwrap().starts_with("converted"));
    let second = std::fs::read_to_string(w.data.join("tools/ffmpeg.second")).unwrap();
    assert!(second.contains("0:s"), "{second}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_whose_look_was_ended_gets_its_quality_the_next_time() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese().await;
    w.run("UPDATE media_file SET quality = NULL, quality_checked_at = NULL");
    let tools =
        |path: &str| w.state.streaming.settings().set("streaming.ffmpeg_path", serde_json::json!(path)).unwrap();
    tools(&super::broken_off::tools_that(&w, "ffprobe", "json", "kill -KILL $$"));
    assert_eq!(w.importer.fill_unknown_qualities(None, 10).await.unwrap(), 0);
    assert_eq!(w.number("SELECT count(*) FROM media_file WHERE quality_checked_at IS NOT NULL"), 0);
    tools("");
    assert_eq!(w.importer.fill_unknown_qualities(None, 10).await.unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_waits_for_a_disk_that_is_not_there() {
    if !have_tools() {
        return;
    }
    let (w, there) = to_convert("mp4", true).await;
    let steps = [(At::Linking, Turn::Fail), (At::Placing, Turn::Kill)];
    assert!(w.importer.clone().with_turns(goes_wrong(&steps)).convert_item(1).await.is_err());
    let root = w.state.catalog.library_path(&w.state.catalog.library(1).unwrap());
    let away = root.with_extension("away");
    std::fs::rename(&root, &away).unwrap();
    w.importer.settle_switches().await.unwrap();
    std::fs::create_dir(&root).unwrap();
    w.importer.settle_switches().await.unwrap();
    assert_eq!(w.number("SELECT count(*) FROM file_switch"), 1);
    std::fs::remove_dir(&root).unwrap();
    std::fs::rename(&away, &root).unwrap();
    w.importer.settle_switches().await.unwrap();
    assert!(whole(&w, &there, true, "the disk is back"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_differs_only_in_its_letters_is_one_file() {
    if !have_tools() {
        return;
    }
    let (w, there) = to_convert("mp4", true).await;
    let old = w.films().0.remove(0);
    let loud = old.with_extension("MP4");
    std::fs::rename(&old, &loud).unwrap();
    w.run("UPDATE media_file SET path = replace(path, '.mp4', '.MP4')");
    let said = w.importer.convert_item(1).await.unwrap();
    assert!(said.starts_with("converted"), "{said}");
    assert!(!whole(&w, &there, true, "letters"));
}

#[tokio::test(flavor = "multi_thread")]
async fn converting_what_was_taken_over_stops_before_the_disk_is_full() {
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    const GB: u64 = 1024 * 1024 * 1024;
    if !have_tools() {
        return;
    }
    let (w, there) = to_convert("mp4", true).await;
    w.state.settings.set("storage.min_free_gb", json!(50)).unwrap();
    let (free, asked) = (Arc::new(AtomicU64::new(50 * GB)), Arc::new(AtomicU64::new(0)));
    let (now, count) = (free.clone(), asked.clone());
    let importer = w.importer.clone().with_room(Arc::new(move |_| {
        count.fetch_add(1, SeqCst);
        Some(now.load(SeqCst))
    }));

    // It is not begun, holds nobody up, and says why.
    assert!(importer.items_to_convert(9).unwrap().is_empty());
    let said = importer.conversions_wait_for_room().unwrap().unwrap();
    assert!(said.contains("50 GB are free, of which 50 GB are to stay free"), "{said}");
    assert!(importer.convert_item(1).await.unwrap().contains("waits for room"));
    assert!(whole(&w, &there, true, "not begun"));

    // What downloads still fetch and unpack is left to them: 4 GB, and for the other protocol twice that.
    for (protocol, enough) in [("torrent", 55), ("usenet", 59)] {
        w.run(&format!(
            "INSERT INTO download (id, item_id, protocol, name, state, total_bytes, done_bytes, created_at)
             VALUES (900, 1, '{protocol}', 'x', 'downloading', 5 * {GB}, {GB}, 1)"
        ));
        free.store(enough * GB - GB, SeqCst);
        assert!(importer.items_to_convert(9).unwrap().is_empty(), "{protocol}");
        assert!(importer.convert_item(1).await.unwrap().contains("waits for room"), "{protocol}");
        let said = importer.conversions_wait_for_room().unwrap().unwrap();
        assert!(said.contains("GB are for what is on its way"), "{said}");
        free.store((enough + 1) * GB, SeqCst);
        assert_eq!(importer.items_to_convert(9).unwrap(), [1], "{protocol}");
        w.run("DELETE FROM download WHERE id = 900");
    }

    // The disk fills up while it is converted.
    free.store(60 * GB, SeqCst);
    assert!(importer.conversions_wait_for_room().unwrap().is_none());
    assert_eq!(importer.items_to_convert(9).unwrap(), [1]);
    let slow = w.data.join("slow-encoder");
    executable(&slow, "#!/bin/sh\nfor last; do :; done\necho half > \"$last\"\nexec sleep 60\n");
    {
        let begun = asked.load(SeqCst);
        let filler = free.clone();
        let (lifecycle, bytes) = (w.state.lifecycle.clone(), std::fs::metadata(&there).unwrap().len());
        let fills = tokio::spawn(async move {
            while asked.load(SeqCst) < begun + 2 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            // Meanwhile nobody else counts on the room it still needs.
            assert_eq!(
                lifecycle.room_spoken_for(None).unwrap() - lifecycle.least_free(),
                bytes - "half\n".len() as u64
            );
            filler.store(50 * GB, SeqCst);
        });
        let said =
            importer.clone().with_tools(move || slow.clone(), || "ffprobe".into()).convert_item(1).await.unwrap();
        fills.await.unwrap();
        assert!(said.contains("it was stopped"), "{said}");
        assert_eq!(w.state.lifecycle.room_spoken_for(None).unwrap(), 50 * GB, "its room is free again");
        assert!(whole(&w, &there, true, "stopped"));
    }

    // It goes on by itself when there is room.
    free.store(60 * GB, SeqCst);
    assert_eq!(importer.items_to_convert(9).unwrap(), [1]);
    assert!(importer.convert_item(1).await.unwrap().starts_with("converted"));
    assert!(!whole(&w, &there, true, "there is room"));

    // And a full disk does not take the kept original, until the takeover is done and 30 days more.
    w.state.settings.set("storage.min_free_gb", json!(100_000)).unwrap();
    w.state.lifecycle.make_room().unwrap();
    assert!(!whole(&w, &there, true, "a full disk"));
    let now = ar_db::now();
    w.run(&format!("INSERT INTO takeover_done (at, report) VALUES ({now}, '{{}}')"));
    w.state.lifecycle.make_room().unwrap();
    assert!(!whole(&w, &there, true, "done today"));
    w.run("UPDATE takeover_go SET created_at = created_at - 31 * 86400; UPDATE takeover_done SET at = at - 31 * 86400");
    w.state.lifecycle.make_room().unwrap();
    assert!(w.films().1.is_empty(), "the 30 days are over, and the disk is full");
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

#[tokio::test(flavor = "multi_thread")]
async fn the_night_leaves_the_room_to_a_file_that_is_being_converted() {
    let w = World::new().await;
    w.state.settings.set("storage.min_free_gb", json!(0)).unwrap();
    let free = || w.state.lifecycle.free_beside_kept_files(1).unwrap().unwrap();
    assert!(free() > 0);
    let room = w.state.lifecycle.room_for_file(&w.data.join("made.up.converting.mp4"), 1 << 60);
    assert!(free() < 0, "a tenth of it is no file at all");
    assert!(!w.state.lifecycle.fits_beside_kept_files(1, 1, false).unwrap(), "nor a season pack");
    drop(room);
    assert!(free() > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_go_has_handed_over_takes_no_place_of_the_night_from_others() {
    let w = World::new().await;
    w.run("DELETE FROM request; UPDATE item SET state = 'not_on_disk'");
    w.films_below(4);
    w.went(500);
    w.run(
        "INSERT INTO takeover_go_title (go_id, title_id, library_id, title, state, changed_at)
             VALUES (1, 501, 1, 'Low Film 501 (2020)', 'free', unixepoch());
         -- The others were looked for before, and these two never.
         UPDATE item SET night_at = 5 WHERE id IN (502, 503);",
    );
    let better = |id: i64| format!("Low.Film.{id}.2020.1080p.BluRay.H.265-UP");
    let all: Vec<String> = (500..504).map(better).collect();
    w.has(&all.iter().map(String::as_str).collect::<Vec<_>>());
    w.state.settings.set("nightly.most_files", json!(2)).unwrap();
    w.night().await;
    assert_eq!(w.open(), [better(502), better(503)]);
    let why = |id: i64| w.text(&format!("SELECT detail FROM night_item WHERE item_id = {id}"));
    assert!(why(500).starts_with("2 better files are enough") && why(501) == why(500));

    // They get the places that nobody else needs.
    w.run("UPDATE download SET state = 'imported'; UPDATE item SET good_enough = 1 WHERE id IN (502, 503)");
    w.run("UPDATE night_run SET started_at = started_at - 86400");
    w.night().await;
    assert_eq!(w.open(), [better(500), better(501)]);
}

#[tokio::test]
async fn a_title_counts_as_handed_over_until_its_takeover_is_done() {
    use ar_db::hands_off::came_and_not_done;
    let w = World::new().await;
    w.films_below(2);
    assert!(came_and_not_done(&w.state.db).unwrap().is_empty());
    w.went(500);
    assert_eq!(came_and_not_done(&w.state.db).unwrap(), [500].into());
    // A file that came later is no file of the takeover.
    w.run("UPDATE media_file SET added_at = unixepoch() + 100 WHERE item_id = 500");
    assert!(came_and_not_done(&w.state.db).unwrap().is_empty());
    w.run("UPDATE media_file SET added_at = 1");
    w.run("INSERT INTO takeover_done (at, report) VALUES (unixepoch() + 1, '{}')");
    assert!(came_and_not_done(&w.state.db).unwrap().is_empty());
}
