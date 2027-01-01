//! H.265 and H.264 before AV1, and a file that is much smaller than the one that is there (docs/nightly-search.md).

use super::night::{PACK, same, single};
use super::*;

/// A release of the film with both sounds, in this codec and by this group.
fn dual(codec: &str, group: &str) -> String {
    format!("Made.Up.Film.2020.1080p.WEB-DL.Dual-Audio.{codec}-{group}")
}

impl World {
    /// What the invented indexer has, with the size of each in megabytes.
    fn has_sized(&self, releases: &[(&str, i64)]) {
        *self.shelf.lock().unwrap() =
            releases.iter().map(|(name, mb)| (name.to_string(), format!("mb-{mb}-{name}"))).collect();
    }

    /// The files are as large as this by what is noted of them, and in this codec.
    fn files_are(&self, mb: i64, codec: &str) {
        let bytes = mb << 20;
        self.run(&format!(
            "UPDATE media_facts SET size_bytes = {bytes}, facts = replace(facts, '\"codec\":\"h264\"', '\"codec\":\"{codec}\"');
             UPDATE media_file SET size_bytes = {bytes};"
        ));
    }

    /// The film is there with both sounds in AV1, and its title wants the dub.
    async fn dub_in_av1(&self, mb: i64) -> PathBuf {
        let there = spoken(&film(self, "plain", "1920x1080", "x"), &["jpn", "eng"]);
        self.run("UPDATE title SET original_language = 'ja', preferences = '[\"Dual Audio\"]' WHERE id = 1");
        let file = self.first(&there).await;
        self.state.streaming.read_facts(file, true).await.unwrap();
        self.run("UPDATE media_file SET quality = 'Bluray-1080p'; UPDATE quality_profile SET cutoff = 'Bluray-1080p'");
        self.files_are(mb, "av1");
        there
    }

    /// The names of the releases of an item in the order a person sees them, and why one stands behind others.
    fn order(&self, item: i64) -> Vec<(String, String)> {
        let releases = self.state.indexers.releases(item).unwrap();
        releases.into_iter().map(|r| (r.title, r.behind.unwrap_or_default())).collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn av1_comes_last_and_a_much_smaller_file_after_the_others_of_its_quality() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese().await;
    w.files_are(1600, "h264");
    let names = [
        dual("AV1", "LIKED"),
        dual("H.264", "TINY"),
        dual("H.265", "GOOD"),
        dual("AV1", "TINY"),
        "Made.Up.Film.2020.1080p.BluRay.Dual-Audio.x265-SMALL".to_string(),
        "Made.Up.Film.2020.1080p.WEB-DL.H.265-NODUB".to_string(),
    ];
    // The release group a person likes does not bring AV1 forward either.
    w.run("UPDATE title SET preferences = '[\"LIKED\", \"Dual Audio\"]' WHERE id = 1");
    w.has_sized(&[
        (&names[0], 900),
        (&names[1], 700),
        (&names[2], 900),
        (&names[3], 250),
        (&names[4], 300),
        (&names[5], 1500),
    ]);
    // By hand nothing is taken, and the order is the same.
    w.state.indexers.search_only(1).await.unwrap();
    let order = w.order(1);
    let by_name: Vec<&str> = order.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(by_name, [&*names[4], &*names[2], &*names[1], &*names[0], &*names[3], &*names[5]]);
    assert_eq!(order[1].1, "");
    assert_eq!(
        order[0].1,
        "Comes after the others of its quality: it has 300 MB and the file here 1.6 GB, so its picture is likely worse."
    );
    assert_eq!(
        order[3].1,
        "Comes after every other release of 720 lines or more: it is AV1, which most Apple TVs cannot play."
    );
    assert!(order[4].1.contains("it is AV1") && order[4].1.ends_with("so its picture is likely worse."), "{order:?}");

    // Quality goes before size.
    let night = w.night().await;
    assert_eq!(w.open(), [names[4].clone()]);
    assert_eq!(night[0].2, "It is H.265; 2 in AV1 with the dub were left, as most Apple TVs cannot play that.");

    // Who asks for AV1 by name gets it.
    w.run(
        "UPDATE title SET preferences = '[\"AV1\", \"Dual Audio\"]' WHERE id = 1; DELETE FROM release;
           UPDATE download SET state = 'cancelled' WHERE state = 'queued';",
    );
    assert_eq!(w.night().await[0].1, "coming");
    assert_eq!(w.open(), [names[0].clone()]);
    assert_eq!(w.order(1)[0].1, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn av1_is_taken_when_nothing_else_has_the_dub() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese().await;
    w.files_are(1600, "h264");
    let small = dual("AV1", "ONLY");
    w.has_sized(&[("Made.Up.Film.2020.1080p.WEB-DL.H.265-NODUB", 1500), (&small, 250)]);
    let night = w.night().await;
    assert_eq!(w.open(), std::slice::from_ref(&small));
    let why = "It is AV1: no other release of 720 lines or more that may be taken has the dub.";
    assert_eq!((night[0].1.as_str(), night[0].2.as_str()), ("coming", why));
    let told = w.text("SELECT message FROM history WHERE kind = 'grabbed' ORDER BY id DESC LIMIT 1");
    assert_eq!(told, format!("Grabbed {small} for its dub. {why}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dub_in_av1_gives_way_to_one_in_h265_and_is_kept() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.dub_in_av1(300).await;
    // None of these: AV1 again, one that says no codec, one without the dub, and a lower quality.
    let fitting = "Made.Up.Film.2020.1080p.BluRay.Dual-Audio.x265-GOOD";
    w.has_sized(&[
        ("Made.Up.Film.2020.1080p.BluRay.Dual-Audio.AV1-TWO", 900),
        ("Made.Up.Film.2020.1080p.BluRay.Dual-Audio-SILENT", 900),
        ("Made.Up.Film.2020.1080p.BluRay.x265-NODUB", 900),
        (&dual("x265", "LOWER"), 900),
    ]);
    let night = w.night().await;
    let none = "No release in H.265 or H.264 that may be taken says that it has the dub.";
    assert_eq!(night, [("codec".to_string(), "nothing".to_string(), none.to_string())]);
    // It is no file without the dub, so it is not looked for every night.
    w.has_sized(&[(fitting, 900)]);
    assert_eq!(w.night().await, []);
    w.run("UPDATE item SET night_at = night_at - 7 * 86400");
    let night = w.night().await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("codec", "coming"), "{night:?}");
    assert_eq!(night[0].2, "It has the dub in H.265; the file here is AV1, which most Apple TVs cannot play.");
    let download = w.last_download();
    assert!(same(&w.there(), &there), "the old file stays until then");

    // One that lost the dub is refused, and so is one that is AV1 after all.
    w.arrived(download, &spoken(&film(&w, "plain", "1920x1080", "x"), &["jpn"]));
    assert_eq!(w.import(download).await.unwrap_err(), "It has no dub, and the file there has one.");
    assert!(same(&w.there(), &there));
    let again = async |name: &str, film: &Path| {
        w.run("UPDATE download SET finished_at = 1, created_at = 1; UPDATE item SET night_at = NULL");
        w.has_sized(&[(name, 900)]);
        assert_eq!(w.night().await[0].1, "coming");
        w.arrived(w.last_download(), film);
        w.import(w.last_download()).await
    };
    if let Some(av1) = in_av1(&there) {
        let why = again("Made.Up.Film.2020.1080p.BluRay.Dual-Audio.x265-LIE", &av1).await.unwrap_err();
        assert_eq!(why, "Its picture is not in H.265 or H.264, whatever its name says.");
        assert!(same(&w.there(), &there));
    }
    let new = spoken(&film(&w, "other", "1920x1080", "y"), &["jpn", "eng"]);
    again("Made.Up.Film.2020.1080p.BluRay.Dual-Audio.x264-GOOD", &new).await.unwrap();
    assert!(same(&w.there(), &new));
    let kept = w.films().1;
    assert!(kept.len() == 1 && same(&std::fs::read(&kept[0]).unwrap(), &there), "{kept:?}");
    // Now it is right.
    let file = w.number("SELECT max(id) FROM media_file");
    w.state.streaming.read_facts(file, true).await.unwrap();
    w.run("UPDATE item SET night_at = NULL");
    assert_eq!(w.night().await, []);
}

/// The same film with its picture in AV1, or nothing where this ffmpeg cannot make that.
fn in_av1(film: &Path) -> Option<PathBuf> {
    let out = film.with_extension("av1.mp4");
    let made = ["libsvtav1", "libaom-av1"].iter().any(|encoder| {
        let mut run = Command::new("ffmpeg");
        run.args(["-v", "error", "-y", "-i"]).arg(film).args(["-map", "0", "-c", "copy", "-c:v", encoder]);
        run.args(if *encoder == "libaom-av1" { ["-cpu-used", "8"] } else { ["-preset", "12"] });
        run.arg(&out).status().is_ok_and(|status| status.success())
    });
    if !made {
        return None;
    }
    // As large as the others here; the rest of it is empty.
    let size = std::fs::metadata(&out).unwrap().len();
    let mut file = std::fs::OpenOptions::new().append(true).open(&out).unwrap();
    std::io::Write::write_all(&mut file, &[&60_000_000u32.to_be_bytes()[..], b"free"].concat()).unwrap();
    file.set_len(size + 60_000_000).unwrap();
    Some(out)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_group_or_a_word_never_puts_av1_in_the_place_of_another_codec() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.first(&film(&w, "plain", "1920x1080", "x")).await;
    w.run(
        "UPDATE media_file SET quality = 'WEB-1080p'; UPDATE title SET preferences = '[\"TWO\"]' WHERE id = 1;
           UPDATE quality_profile SET cutoff = 'WEB-1080p'",
    );
    w.state.settings.set("nightly.words", json!(true)).unwrap();
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.AV1-TWO"]);
    let night = w.night().await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("words", "nothing"), "{night:?}");
    w.run("UPDATE item SET night_at = NULL");
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.AV1-TWO", "Made.Up.Film.2020.1080p.WEB-DL.x264-TWO"]);
    w.night().await;
    assert_eq!(w.open(), ["Made.Up.Film.2020.1080p.WEB-DL.x264-TWO"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_in_av1_waits_for_the_episodes_that_have_another_release() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese_show(4).await;
    let av1 = PACK.replace("H.265", "AV1");
    // The pack alone, in AV1: better than no dub.
    w.has(&[&av1]);
    w.night().await;
    assert_eq!(w.open(), std::slice::from_ref(&av1));
    w.run(
        "UPDATE download SET state = 'cancelled' WHERE state = 'queued'; DELETE FROM release; DELETE FROM pack_item;
           DELETE FROM download WHERE wish IS NOT NULL; UPDATE season_search SET searched_at = 0;",
    );
    // One in H.265 goes before it, whatever else is there.
    w.has(&[&av1, PACK]);
    w.night().await;
    assert_eq!(w.open(), [PACK]);
    w.run(
        "UPDATE download SET state = 'cancelled' WHERE state = 'queued'; DELETE FROM release; DELETE FROM pack_item;
           DELETE FROM download WHERE wish IS NOT NULL; UPDATE season_search SET searched_at = 0;",
    );
    // The first episode is only in the pack; the third and the fourth have their own.
    w.has(&[&av1, &single(3), &single(4)]);
    w.night().await;
    assert_eq!(w.open(), [single(3), single(4)]);
}

/// The profile allows everything, the low resolutions last.
const ANY: &str = "UPDATE quality_profile SET cutoff = NULL, qualities =
    '[\"Bluray-2160p\",\"WEB-2160p\",\"Bluray-1080p\",\"WEB-1080p\",\"WEB-720p\",\"WEB-480p\",\"DVD\",\"SDTV\"]'";

#[tokio::test(flavor = "multi_thread")]
async fn a_release_below_720_lines_does_not_go_before_av1() {
    if !have_tools() {
        return;
    }
    let (av1, low_av1) = (dual("AV1", "ONE"), "Made.Up.Film.2020.480p.WEB-DL.Dual-Audio.AV1-LOW");
    let (dvd, hd) =
        ("Made.Up.Film.2020.DVDRip.Dual-Audio.x264-DISC", "Made.Up.Film.2020.720p.WEB-DL.Dual-Audio.x264-HD");
    let sizes = [(low_av1, 300), (dvd, 1200), (hd, 900), (&*av1, 900)];
    // The same for a dub, where each of them is a lower quality than the file there, and for what is missing.
    for missing in [false, true] {
        let w = World::new().await;
        w.run(ANY);
        if missing {
            w.run("UPDATE title SET original_language = 'ja', preferences = '[\"Dual Audio\"]' WHERE id = 1");
        } else {
            w.japanese().await;
            w.files_are(1600, "h264");
            w.run("UPDATE media_file SET quality = 'Bluray-1080p'");
        }
        w.has_sized(&sizes);
        w.state.indexers.search_only(1).await.unwrap();
        let order = w.order(1);
        let by_name: Vec<&str> = order.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(by_name, [hd, &*av1, dvd, low_av1], "missing: {missing}");
        assert!(order[1].1.starts_with("Comes after every other release of 720 lines or more: it is AV1"), "{order:?}");
        assert!(order[3].1.starts_with("Comes after every other release: it is AV1"), "{order:?}");
        // Without the one in 720p it is AV1 and not the disc.
        w.run("DELETE FROM release");
        w.has_sized(&[sizes[0], sizes[1], sizes[3]]);
        w.night().await;
        assert_eq!(w.open(), std::slice::from_ref(&av1), "missing: {missing}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_low_release_of_one_episode_does_not_hold_a_pack_in_av1() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese_show(4).await;
    w.run(ANY);
    let av1 = PACK.replace("H.265", "AV1");
    let low = [3, 4].map(|n| format!("Made.Up.Show.S01E0{n}.480p.WEB-DL.Dual-Audio.H.264-LOW"));
    w.has(&[&av1, &low[0], &low[1]]);
    w.night().await;
    assert_eq!(w.open(), [av1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_better_quality_alone_is_no_reason_for_av1() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = film(&w, "plain", "1920x1080", "x");
    let file = w.first(&there).await;
    w.state.streaming.read_facts(file, true).await.unwrap();
    w.run(ANY);
    w.run("UPDATE media_file SET quality = 'WEB-1080p'");
    const AV1: &str = "Made.Up.Film.2020.2160p.WEB-DL.AV1-LARGE";
    let again = async |sql: &str| {
        w.run(
            "UPDATE item SET night_at = NULL; UPDATE download SET state = 'cancelled' WHERE state = 'queued';
               UPDATE download SET created_at = 1; DELETE FROM release;",
        );
        w.run(sql);
        w.night().await
    };
    w.has(&[AV1]);
    let night = again("").await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("quality", "nothing"), "{night:?}");
    // Asked for by name, in the place of AV1, and in the place of a picture of fewer than 720 lines.
    for (sql, back) in [
        ("UPDATE title SET preferences = '[\"AV1\"]' WHERE id = 1", "UPDATE title SET preferences = '[]' WHERE id = 1"),
        (
            "UPDATE media_facts SET facts = replace(facts, '\"codec\":\"h264\"', '\"codec\":\"av1\"')",
            "UPDATE media_facts SET facts = replace(facts, '\"codec\":\"av1\"', '\"codec\":\"h264\"')",
        ),
        ("UPDATE media_file SET quality = 'DVD'", "UPDATE media_file SET quality = 'WEB-1080p'"),
    ] {
        again(sql).await;
        assert_eq!(w.open(), [AV1], "{sql}");
        w.run(back);
    }
    // One that is AV1 and does not say so is found out by its picture.
    let Some(new) = in_av1(&film(&w, "other", "1920x1080", "y")) else { return };
    w.has(&["Made.Up.Film.2020.1080p.BluRay-SILENT"]);
    assert_eq!(again("").await[0].1, "coming");
    w.arrived(w.last_download(), &new);
    let why = w.import(w.last_download()).await.unwrap_err();
    assert_eq!(why, "Its picture is in AV1, which most Apple TVs cannot play, and the file there is not.");
    assert!(same(&w.there(), &there));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_in_av1_for_a_missing_episode_leaves_the_others_alone() {
    if !have_tools() {
        return;
    }
    for by_hand in [false, true] {
        let w = World::new().await;
        let there = w.japanese_show(1).await;
        w.run("UPDATE title SET preferences = '[]' WHERE id = 2");
        let Some(new) = in_av1(&there) else { return };
        w.state.lifecycle.transition(12, ItemState::Wanted, None).unwrap();
        w.state.lifecycle.transition(12, ItemState::Downloading, None).unwrap();
        let download = w.download("Made.Up.Show.S01.1080p.BluRay.AV1-PACK", "");
        w.run(&format!("UPDATE download SET item_id = 12, by_hand = {by_hand} WHERE id = {download}"));
        w.pack_arrived(download, &[("S01E01", &new), ("S01E02", &new)]);
        w.import(download).await.unwrap();
        assert!(same(&w.file_of(2), &new), "better than none");
        // Who takes the pack by hand wants it.
        assert!(same(&w.file_of(1), if by_hand { &new } else { &there }), "by hand: {by_hand}");
    }
}
