//! What a name says of the dub, in every place that reads it (docs/nightly-search.md, *What a name says of the dub*): a library
//! that takes English, and a film and a series made in Japanese.

use super::night::{DUAL, PACK, single};
use super::*;

/// Names that were once taken for the dub, all of a better quality than the one that has it.
const OTHERS: [&str; 4] = [
    "Made.Up.Film.2020.German.DL.1080p.BluRay.x265-GER",
    "Made.Up.Film.2020.PL.DUAL.1080p.BluRay.x265-POL",
    "Made.Up.Film.2020.iTALiAN.MULTi.1080p.BluRay.x265-ITA",
    "Made.Up.Film.2020.1080p.CHANNEL.TV-DL.JPN.AAC2.0.H.265.MSubs-JAP",
];

#[tokio::test(flavor = "multi_thread")]
async fn a_night_takes_no_dub_of_another_language() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese().await;
    w.has(&OTHERS);
    let night = w.night().await;
    assert_eq!(night[0].1, "nothing", "{night:?}");
    assert!(w.open().is_empty());
    // Nor what comes with the newest releases.
    let lacking = w.state.file_rules.files_without_dub().unwrap();
    assert_eq!(w.state.indexers.poll_feeds(&lacking).await.unwrap().dubs, 0);
    assert!(w.open().is_empty());

    w.run("UPDATE item SET night_at = NULL");
    w.has(&[OTHERS[0], OTHERS[1], OTHERS[2], OTHERS[3], DUAL]);
    w.night().await;
    assert_eq!(w.open(), [DUAL]);
    // A person sees the same: which languages, and no dub that counts.
    let shown = w.state.indexers.releases(1).unwrap();
    let said = |name: &str| {
        let said = &shown.iter().find(|r| r.title == name).unwrap().said;
        (said.languages.join(" "), said.dub)
    };
    assert_eq!(said(OTHERS[0]), ("de".into(), None));
    assert_eq!(said(OTHERS[1]), ("pl".into(), None));
    assert_eq!(said(OTHERS[3]), ("ja".into(), None));
    assert_eq!(said(DUAL), (String::new(), Some("both")));
}

#[tokio::test(flavor = "multi_thread")]
async fn no_season_pack_in_another_language_comes_for_the_dub() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese_show(3).await;
    w.has(&[
        "Made.Up.Show.S01.German.DL.1080p.BluRay.x265-GER",
        "Made.Up.Show.S01.1080p.CHANNEL.TV-DL.JPN.H.265.MSubs-JAP",
    ]);
    let night = w.night().await;
    assert!(w.open().is_empty(), "{night:?}");
    w.run("UPDATE item SET night_at = NULL; DELETE FROM season_search; DELETE FROM season_served");
    w.has(&["Made.Up.Show.S01.German.DL.1080p.BluRay.x265-GER", PACK, &single(1)]);
    w.night().await;
    assert_eq!(w.open(), [PACK]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_film_that_must_have_the_dub_takes_none_of_another_language() {
    let w = World::new().await;
    w.run("UPDATE title SET original_language = 'ja', required = '[\"Dual Audio | Dual\"]' WHERE id = 1");
    w.has(&OTHERS);
    assert_eq!(w.night().await[0].1, "nothing");
    assert!(w.open().is_empty());
    w.has(&[OTHERS[1], DUAL]);
    w.night().await;
    assert_eq!(w.open(), [DUAL]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_film_that_prefers_the_dub_does_not_prefer_another_language() {
    let w = World::new().await;
    w.run("UPDATE title SET original_language = 'ja', preferences = '[\"Dual Audio | Dual\"]' WHERE id = 1");
    // By its quality the Polish one comes first; what is preferred goes before that.
    w.has(&[OTHERS[1], DUAL]);
    w.night().await;
    assert_eq!(w.open(), [DUAL]);
    let releases = w.state.indexers.releases(1).unwrap();
    assert!(releases.iter().find(|r| r.title == OTHERS[1]).unwrap().preferred.is_empty());
}
