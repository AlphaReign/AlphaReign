//! A better file takes the place of one with the same name (docs/nightly-search.md), and something goes wrong on the way,
//! or the server is killed: one of the two is always there, and the other is not lost.

use super::left_alone::goes_wrong;
use super::night::{DUAL, same};
use super::*;
use ar_import::switch::{At, Turn};

impl World {
    /// The import of a whole download that was read to its end.
    async fn import_with(&self, importer: &Importer, download: i64) -> Result<(), ImportError> {
        let folder = self.state.usenet.folder_of(download).unwrap().unwrap();
        match importer.import_download(download, &folder).await {
            Err(ImportError::NotProven(files)) => {
                self.state.file_rules.prove(download, &files).await.unwrap();
                importer.import_download(download, &folder).await.map(|_| ())
            }
            other => other.map(|_| ()),
        }
    }

    /// Every file of the library, with those nobody should see.
    fn everything(&self) -> Vec<String> {
        fn walk(dir: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                match entry.path() {
                    path if path.is_dir() => walk(&path, out),
                    // The pictures of the title, and the mark of the folder, are nothing of this.
                    path if path.extension().is_some_and(|e| ["mp4", "srt", "part"].iter().any(|end| e == *end)) => {
                        out.push(path.file_name().unwrap().to_string_lossy().into_owned());
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.state.catalog.library_path(&self.state.catalog.library(1).unwrap()), &mut out);
        out
    }
}

/// A film without the dub, with subtitles beside it, and a whole download of the same name that has it.
async fn to_replace() -> (World, PathBuf, PathBuf, i64) {
    let w = World::new().await;
    let there = w.japanese().await;
    // It has the name that the new one gets.
    let old = w.films().0.remove(0);
    let named = old.with_file_name(old.file_name().unwrap().to_string_lossy().replace("WEB-2160p", "WEB-1080p"));
    assert_ne!(old, named);
    std::fs::rename(&old, &named).unwrap();
    w.run("UPDATE media_file SET path = replace(path, 'WEB-2160p', 'WEB-1080p')");
    std::fs::write(named.with_extension("en.srt"), "words").unwrap();
    let download = w.taken(DUAL).await;
    let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
    w.arrived(download, &dub);
    (w, there, dub, download)
}

const STEPS: [At; 6] = [At::Written, At::Linking, At::Kept, At::Placing, At::Placed, At::OldGone];

/// Whether the file that is there, and the one that comes, can get a second name.
const DISKS: [(Turn, Turn); 3] = [(Turn::Go, Turn::Go), (Turn::Fail, Turn::Go), (Turn::Fail, Turn::Fail)];

#[tokio::test(flavor = "multi_thread")]
async fn an_import_that_is_broken_off_leaves_the_file_from_before_and_is_done_again() {
    if !have_tools() {
        return;
    }
    // Disks that know second names and those that do not, for the file that is there and for the one that comes.
    for (link, bring) in DISKS {
        let kills = STEPS.into_iter().map(|step| (step, Turn::Kill));
        for (step, turn) in kills.chain([(At::Placing, Turn::Fail), (At::Placed, Turn::Fail)]) {
            let (w, there, dub, download) = to_replace().await;
            let when = format!("{link:?} {bring:?} {step:?} {turn:?}");
            let turns = goes_wrong(&[(step, turn), (At::Linking, link), (At::Bringing, bring)]);
            let said = w.import_with(&w.importer.clone().with_turns(turns), download).await;
            assert!(said.is_err(), "{when}\n  {}", w.all_there_is());
            let open = w.number("SELECT count(*) FROM file_switch");
            assert_eq!(open, i64::from(turn == Turn::Kill), "{when}: {said:?}\n  {}", w.all_there_is());
            if link == Turn::Go {
                assert_eq!(w.films().0.len(), 1, "{when}: at no moment there is none");
            }
            if turn == Turn::Kill {
                w.importer.settle_switches().await.unwrap();
                assert_eq!(w.number("SELECT count(*) FROM file_switch"), 0, "{when}");
            }
            // As if nothing had been, and the download has its file.
            assert!(same(&w.there(), &there), "{when}");
            assert_eq!(w.everything().len(), 2, "{when}: {:?}", w.everything());
            assert!(w.importer.kept_files(Some(1)).unwrap().is_empty(), "{when}");
            let folder = w.state.usenet.folder_of(download).unwrap().unwrap();
            assert!(same(&std::fs::read(folder.join("film.mp4")).unwrap(), &dub), "{when}");

            w.import(download).await.unwrap();
            assert!(same(&w.there(), &dub), "{when}");
            let kept = w.films().1;
            assert!(kept.len() == 1 && same(&std::fs::read(&kept[0]).unwrap(), &there), "{when}: {kept:?}");
            assert_eq!(std::fs::read_to_string(kept[0].with_extension("en.srt")).unwrap(), "words", "{when}");
            assert_eq!(w.everything().len(), 3, "{when}: {:?}", w.everything());
            // It can be put back.
            let old = w.importer.kept_files(Some(1)).unwrap();
            assert_eq!(old.len(), 1, "{when}");
            w.importer.put_back_kept(old[0].media_file_id).unwrap();
            assert!(same(&w.there(), &there), "{when}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_could_not_be_checked_is_not_refused() {
    if !have_tools() {
        return;
    }
    let (w, there, dub, download) = to_replace().await;
    // The program that looks into files does not start; one that runs out of time is the same.
    w.state.streaming.settings().set("streaming.ffmpeg_path", serde_json::json!("/there/is/none")).unwrap();
    let said = w.import_with(&w.importer, download).await;
    assert!(matches!(said, Err(ImportError::CannotTell(_))), "{said:?}");
    // The file from before stays, and the release stays allowed: the job is tried again.
    assert!(same(&w.there(), &there));
    assert!(w.state.indexers.blocklist(10).unwrap().is_empty());
    assert_eq!(w.text("SELECT state FROM download ORDER BY id DESC LIMIT 1"), "importing");
    w.state.streaming.settings().set("streaming.ffmpeg_path", serde_json::json!("")).unwrap();
    w.import_with(&w.importer, download).await.unwrap();
    assert!(same(&w.there(), &dub));
}

/// The real tools, but the one that gets these words does this instead. To be set as the folder of ffmpeg.
pub(super) fn tools_that(w: &World, tool: &str, with: &str, does: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = w.data.join("tools");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["ffmpeg", "ffprobe"] {
        let other = if name == tool { format!("case \"$*\" in *{with}*) {does};; esac\n") } else { String::new() };
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{other}exec {name} \"$@\"\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir.to_string_lossy().into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_did_not_end_by_itself_refuses_no_file() {
    if !have_tools() {
        return;
    }
    let (w, there, dub, download) = to_replace().await;
    let tools =
        |path: &str| w.state.streaming.settings().set("streaming.ffmpeg_path", serde_json::json!(path)).unwrap();
    // The first look at a new file, the second by the rules, and the reading to its end.
    for (tool, with) in [("ffprobe", "json"), ("ffprobe", "show_chapters"), ("ffmpeg", "progress")] {
        for signal in ["KILL", "TERM", "HUP", "SEGV"] {
            let when = format!("{tool} {with} {signal}");
            tools(&tools_that(&w, tool, with, &format!("kill -{signal} $$")));
            let folder = w.state.usenet.folder_of(download).unwrap().unwrap();
            match w.importer.import_download(download, &folder).await {
                Err(ImportError::CannotTell(_)) if tool == "ffprobe" => {}
                Err(ImportError::NotProven(files)) if tool == "ffmpeg" => {
                    assert!(w.state.file_rules.prove(download, &files).await.is_err(), "{when}");
                }
                other => panic!("{when}: {other:?}"),
            }
            assert!(same(&w.there(), &there), "{when}");
            assert!(same(&std::fs::read(folder.join("film.mp4")).unwrap(), &dub), "{when}");
            assert!(w.state.indexers.blocklist(10).unwrap().is_empty(), "{when}");
            assert_eq!(w.text("SELECT state FROM download ORDER BY id DESC LIMIT 1"), "importing", "{when}");
        }
    }
    tools("");
    w.import_with(&w.importer, download).await.unwrap();
    assert!(same(&w.there(), &dub));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_could_never_be_read_to_its_end_is_kept_off_for_a_while_only() {
    if !have_tools() {
        return;
    }
    let (w, there, dub, download) = to_replace().await;
    assert!(w.state.file_rules.prove_given_up(download, "ffmpeg: it crashed with signal 11").unwrap());
    assert!(same(&w.there(), &there));
    let folder = w.state.usenet.folder_of(download).unwrap().unwrap();
    assert!(same(&std::fs::read(folder.join("film.mp4")).unwrap(), &dub));
    assert_eq!(w.number("SELECT count(*) FROM blocklist WHERE until IS NOT NULL"), 1);
    assert_eq!(w.number("SELECT count(*) FROM blocklist WHERE until IS NULL"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_that_goes_well_on_every_kind_of_disk() {
    if !have_tools() {
        return;
    }
    for (link, bring) in DISKS {
        let (w, there, dub, download) = to_replace().await;
        let importer = w.importer.clone().with_turns(goes_wrong(&[(At::Linking, link), (At::Bringing, bring)]));
        w.import_with(&importer, download).await.unwrap();
        assert!(same(&w.there(), &dub));
        let kept = w.films().1;
        assert!(kept.len() == 1 && same(&std::fs::read(&kept[0]).unwrap(), &there), "{link:?} {bring:?}");
        assert_eq!((w.everything().len(), w.number("SELECT count(*) FROM file_switch")), (3, 0));
    }
}

/// Hidden names that are written down.
const PARTS: &str = "SELECT count(*) FROM file_part";

impl World {
    /// The hidden names in the library.
    fn parts(&self) -> Vec<String> {
        self.everything().into_iter().filter(|name| name.ends_with(".part")).collect()
    }

    /// The file of the download is needed where it lies, as one that is still shared is.
    fn stays(&self, download: i64) {
        self.run(&format!("UPDATE download SET protocol = 'torrent' WHERE id = {download}"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kill_before_the_switch_is_written_down_leaves_nothing() {
    if !have_tools() {
        return;
    }
    // A second name of the download, for one that is moved and one that stays; and a copy of it.
    for (stays, bring) in [(false, Turn::Go), (true, Turn::Go), (true, Turn::Fail)] {
        for (step, parts) in [(At::Bringing, 0), (At::Brought, 1)] {
            // The next start removes it, or the import that is done again.
            for start in [true, false] {
                let (w, there, dub, download) = to_replace().await;
                if stays {
                    w.stays(download);
                }
                let when = format!("{stays} {bring:?} {step:?} {start}");
                // Somebody else's file with such a name.
                let folder = w.films().0[0].parent().unwrap().to_path_buf();
                let foreign = folder.join(format!(".film.mp4.{}.1.part", std::process::id()));
                std::fs::write(&foreign, "not ours").unwrap();
                let turns = goes_wrong(&[(step, Turn::Kill), (At::Bringing, bring)]);
                assert!(w.import_with(&w.importer.clone().with_turns(turns), download).await.is_err(), "{when}");
                assert_eq!(w.number("SELECT count(*) FROM file_switch"), 0, "{when}");
                assert_eq!((w.number(PARTS), w.parts().len()), (1, parts + 1), "{when}: {:?}", w.parts());
                let left = w.parts().into_iter().find(|name| !foreign.ends_with(name));
                if let (Some(left), Turn::Fail) = (&left, bring) {
                    // The copy was not whole yet.
                    std::fs::File::options().write(true).open(folder.join(left)).unwrap().set_len(10).unwrap();
                }
                if start {
                    w.importer.settle_switches().await.unwrap();
                    assert_eq!((w.number(PARTS), w.parts().len()), (0, 1), "{when}: {:?}", w.parts());
                }
                assert!(same(&w.there(), &there), "{when}");
                let source = w.state.usenet.folder_of(download).unwrap().unwrap().join("film.mp4");
                assert!(same(&std::fs::read(&source).unwrap(), &dub), "{when}");

                w.import_with(&w.importer, download).await.unwrap();
                assert!(same(&w.there(), &dub), "{when}");
                assert_eq!((w.number(PARTS), w.parts().len()), (0, 1), "{when}: {:?}", w.parts());
                assert_eq!(source.is_file() && same(&std::fs::read(&source).unwrap(), &dub), stays, "{when}");
                assert_eq!(std::fs::read_to_string(&foreign).unwrap(), "not ours", "{when}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_copy_of_a_new_file_stays_also_under_a_hidden_name() {
    if !have_tools() {
        return;
    }
    let (w, _, dub, download) = to_replace().await;
    let turns = goes_wrong(&[(At::Brought, Turn::Kill)]);
    assert!(w.import_with(&w.importer.clone().with_turns(turns), download).await.is_err());
    let source = w.state.usenet.folder_of(download).unwrap().unwrap().join("film.mp4");
    let left = w.films().0[0].parent().unwrap().join(w.parts().remove(0));
    // Its library is not there now: that says nothing.
    let root = w.state.catalog.library_path(&w.state.catalog.library(1).unwrap());
    let away = root.with_extension("away");
    std::fs::rename(&root, &away).unwrap();
    std::fs::create_dir(&root).unwrap();
    w.importer.settle_switches().await.unwrap();
    assert_eq!(w.number(PARTS), 1);
    std::fs::remove_dir(&root).unwrap();
    std::fs::rename(&away, &root).unwrap();
    // The download is gone, or another file has its name.
    std::fs::rename(&source, source.with_extension("away")).unwrap();
    w.importer.settle_switches().await.unwrap();
    std::fs::write(&source, "another").unwrap();
    w.importer.settle_switches().await.unwrap();
    assert!(same(&std::fs::read(&left).unwrap(), &dub));
    assert_eq!(w.number(PARTS), 1);
    // It is there again.
    std::fs::rename(source.with_extension("away"), &source).unwrap();
    w.importer.settle_switches().await.unwrap();
    assert!(!left.exists() && same(&std::fs::read(&source).unwrap(), &dub));
    assert_eq!(w.number(PARTS), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kill_while_a_file_comes_in_beside_another_name_leaves_nothing() {
    if !have_tools() {
        return;
    }
    for bring in [Turn::Go, Turn::Fail] {
        let w = World::new().await;
        let there = w.japanese().await;
        let download = w.taken(DUAL).await;
        let dub = spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn", "eng"]);
        w.arrived(download, &dub);
        w.stays(download);
        let turns = goes_wrong(&[(At::Brought, Turn::Kill), (At::Bringing, bring)]);
        assert!(w.import_with(&w.importer.clone().with_turns(turns), download).await.is_err());
        assert_eq!((w.number(PARTS), w.parts().len()), (1, 1), "{bring:?}");
        assert!(same(&w.there(), &there), "{bring:?}");
        w.importer.settle_switches().await.unwrap();
        assert_eq!((w.number(PARTS), w.parts().len()), (0, 0), "{bring:?}");
        let importer = w.importer.clone().with_turns(goes_wrong(&[(At::Bringing, bring)]));
        w.import_with(&importer, download).await.unwrap();
        assert!(same(&w.there(), &dub), "{bring:?}");
        assert_eq!((w.number(PARTS), w.parts().len()), (0, 0), "{bring:?}");
    }
}
