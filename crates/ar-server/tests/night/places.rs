//! How many better files a night brings, and that a download that fails gives its places back (docs/nightly-search.md).

use ar_rules::night::NightItem;

use super::night::{DUAL, PACK, single};
use super::*;

const BETTER_FILM: &str = "Low.Film.500.2020.1080p.BluRay.H.265-UP";

impl World {
    /// The last download ends with a failure, as the downloader notes it.
    fn fails(&self, why: &str) {
        let id = self.last_download();
        let sql = "UPDATE download SET state = 'failed', error = ?1, finished_at = ?2 WHERE id = ?3";
        self.db().write().execute(sql, params![why, now(), id]).unwrap();
        self.state.indexers.download_failed(id, why, ar_indexers::Blame::Release).unwrap();
    }

    /// The job runs, as it does every few minutes. No new night begins by the clock.
    async fn the_job_runs(&self) {
        self.state.settings.set("nightly.enabled", json!(false)).unwrap();
        assert!(self.state.file_rules.night_work().await.unwrap().over);
    }

    fn row(&self, item: i64) -> NightItem {
        let run = self.state.file_rules.nights().unwrap()[0].id;
        self.state.file_rules.night_items(run).unwrap().into_iter().find(|i| i.item_id == item).unwrap()
    }

    fn failed(&self, item: i64) -> Vec<String> {
        self.row(item).failed.into_iter().map(|f| format!("{}: {}", f.release, f.why)).collect()
    }

    fn report(&self) -> ar_rules::night::Night {
        self.state.file_rules.nights().unwrap().remove(0)
    }

    fn calls(&self) -> i64 {
        self.number("SELECT coalesce(sum(calls), 0) FROM indexer_query")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_fails_gives_its_places_back_and_the_next_best_comes_first() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese_show(3).await;
    w.films_below(1);
    w.state.settings.set("nightly.most_files", json!(3)).unwrap();
    let second = PACK.replace("PACK", "SECOND");
    let singles: Vec<String> = (1..=3).map(single).collect();
    w.has(&[PACK, &second, &singles[0], &singles[1], &singles[2], BETTER_FILM]);
    w.night().await;
    let first = w.open();
    assert!(first.len() == 1 && first[0].contains(".S01."), "{first:?}");
    let film = w.row(500);
    assert_eq!((film.state.as_str(), film.detail.unwrap().starts_with("3 better files are enough")), ("skipped", true));
    assert_eq!(
        w.number("SELECT count(*) FROM item WHERE id = 500 AND night_at IS NOT NULL"),
        0,
        "it keeps its place in line"
    );

    // The pack fails after the night had looked for everything: the other pack comes for the same episodes, and nobody is asked.
    let asked = w.calls();
    w.fails("the archive is broken");
    w.the_job_runs().await;
    let then = w.open();
    assert!(then.len() == 1 && then[0].contains(".S01.") && then != first, "{then:?}");
    assert_eq!(w.calls(), asked);
    for episode in [11, 12, 13] {
        assert_eq!(w.row(episode).state, "coming");
        assert_eq!(w.failed(episode), [format!("{}: the archive is broken", first[0])]);
    }
    assert_eq!(w.row(500).state, "skipped", "the places are taken again");

    // That fails too. Two failures within an hour hold the first episode back; the others come one by one, and the film has the place.
    w.fails("it is incomplete");
    w.the_job_runs().await;
    assert_eq!(w.open(), [single(2), single(3), BETTER_FILM.to_string()]);
    assert!(w.row(11).detail.unwrap().starts_with("Two downloads failed within an hour"));
    assert_eq!(w.failed(12).len(), 2);
    let report = w.report();
    assert_eq!((report.failed, report.found, report.ended.as_deref()), (2, 3, Some("done")));
    assert_eq!((report.most, report.most_why.as_deref()), (Some(3), Some("files")));

    // Nothing failed since: the night stays over.
    w.the_job_runs().await;
    assert_eq!(w.open().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_night_whose_hours_are_over_does_not_go_on_and_a_stopped_download_is_not_replaced() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese_show(2).await;
    w.state.settings.set("nightly.most_files", json!(1)).unwrap();
    w.has(&[&single(1), &single(1).replace("TWO", "THREE"), &single(2)]);
    w.night().await;
    assert_eq!(w.open().len(), 1);
    // A person stops it: its episode is left alone, and the other one has the place.
    w.run("UPDATE download SET state = 'cancelled', finished_at = unixepoch() WHERE state = 'queued'");
    w.the_job_runs().await;
    assert_eq!(w.open(), [single(2)]);

    w.run("UPDATE night_run SET started_at = started_at - 7 * 3600");
    w.fails("it is incomplete");
    w.the_job_runs().await;
    assert!(w.open().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_report_says_what_failed_for_something_missing_and_what_came_instead() {
    let w = World::new().await;
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.H.265-ONE", "Made.Up.Film.2020.1080p.WEB-DL.H.265-TWO"]);
    w.night().await;
    let first = w.open().remove(0);
    w.fails("it is incomplete");
    let then = w.open().remove(0);
    assert_ne!(first, then, "the next release is taken at once, as by day");
    w.the_job_runs().await;
    let row = w.row(1);
    assert_eq!((row.state.as_str(), row.release), ("coming", Some(then)));
    assert_eq!(w.failed(1), [format!("{first}: it is incomplete")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_night_brings_no_more_than_a_tenth_of_the_free_room() {
    if !have_tools() {
        return;
    }
    let mut w = World::new().await;
    w.japanese_show(2).await;
    w.has(&[&single(1), &single(2)]);
    let rules = w.state.file_rules.clone();
    // A full disk.
    w.state.file_rules = rules.clone().with_free_room(|| Some(0));
    w.night().await;
    assert!(w.open().is_empty() && w.row(11).detail.unwrap().contains("a tenth of the free room"));
    // Room for one of 9 GB.
    w.state.file_rules = rules.with_free_room(|| Some(100_000_000_000));
    w.night().await;
    assert_eq!(w.open(), [single(1)]);
    assert_eq!(w.row(12).state, "skipped");
    let report = w.report();
    assert_eq!((report.most, report.most_why.as_deref()), (Some(1), Some("room")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_line_brings_what_it_can_in_the_hours_that_are_left() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese().await;
    w.japanese_show(2).await;
    w.run("UPDATE item SET state = 'on_disk' WHERE id = 1");
    w.has(&[DUAL, &single(1), &single(2)]);
    // A million bytes a second: in six hours two of 9 GB.
    let id = w.download("Made.Up.Before.2020.1080p.WEB-DL.H.265-ONE", "");
    w.run(&format!(
        "UPDATE download SET state = 'imported', total_bytes = 1000000000, started_at = 1000, finished_at = 2000 WHERE id = {id}"
    ));
    w.night().await;
    assert_eq!(w.open().len(), 2);
    let report = w.report();
    assert_eq!((report.most, report.most_why.as_deref()), (Some(2), Some("time")));
}
