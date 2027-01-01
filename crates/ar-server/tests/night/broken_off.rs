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
                self.state.file_rules.prove(download, &files, None).await.unwrap();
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
            assert!(said.is_err(), "{when}");
            let open = w.number("SELECT count(*) FROM file_switch");
            assert_eq!(open, i64::from(turn == Turn::Kill), "{when}");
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
