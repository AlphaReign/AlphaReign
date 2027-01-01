//! A file somebody reported stays until another release is in its place (docs/nightly-search.md).

use super::night::same;
use super::*;

const HERE: &str = "Made.Up.Film.2020.1080p.WEB-DL.H.264-HERE";
const ONE: &str = "Made.Up.Film.2020.1080p.WEB-DL.H.264-ONE";
const TWO: &str = "Made.Up.Film.2020.1080p.WEB-DL.H.264-TWO";

impl World {
    /// The film is there, and somebody reports it.
    async fn reported(&self, languages: &[&str]) -> PathBuf {
        let there = spoken(&film(self, "plain", "1920x1080", "x"), languages);
        let file = self.first(&there).await;
        self.state.streaming.read_facts(file, true).await.unwrap();
        self.run(&format!(
            "INSERT OR IGNORE INTO user (id, username, role, created_at) VALUES (2, 'alex', 'user', 1);
             UPDATE title SET original_language = 'en' WHERE id = 1;
             UPDATE media_file SET quality = 'WEB-1080p', release_name = '{HERE}';"
        ));
        there
    }

    /// An admin has the file replaced, by the call the apps make.
    fn replace(&self) -> String {
        let problem = self.state.lifecycle.report_problem(2, 1, "audio", "no sound after an hour").unwrap();
        self.state.lifecycle.resolve_problem(problem.id, 1, "replace").unwrap().resolution.unwrap()
    }

    /// What the page of the film says.
    fn says(&self) -> String {
        self.text("SELECT coalesce(state_detail, '') FROM item WHERE id = 1")
    }

    fn resolution(&self) -> String {
        self.text("SELECT resolution FROM problem ORDER BY id DESC LIMIT 1")
    }

    fn told(&self, user: i64) -> Vec<String> {
        self.state.lifecycle.notices(user).unwrap().0.into_iter().map(|n| n.message).collect()
    }

    fn fetched(&self) -> String {
        self.text("SELECT coalesce(group_concat(name, ' '), '') FROM download WHERE wish = 'reported' ORDER BY id")
    }

    /// Some hours go by, so that two releases that were not right do not hold the next.
    fn hours_go_by(&self) {
        self.run("UPDATE download SET finished_at = finished_at - 86400 WHERE finished_at IS NOT NULL");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reported_file_stays_until_another_release_took_its_place_and_is_kept() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.reported(&["eng"]).await;
    // Its own release again, one of a lower quality, one that is dubbed only, and one that fits.
    w.has(&[HERE, "Made.Up.Film.2020.720p.WEB-DL.H.264-LOW", "Made.Up.Film.2020.1080p.WEB-DL.Dubbed.H.264-DUB", ONE]);
    assert!(w.replace().contains("is looking for another release"));
    assert!(same(&w.there(), &there));
    assert!(w.says().contains("The file stays until the new one is here"));
    assert_eq!(w.told(2), ["AlphaReign is looking for another copy of Made Up Film"]);

    w.state.file_rules.work().await.unwrap();
    assert_eq!(w.fetched(), ONE);
    assert!(w.says().contains("on its way"), "{}", w.says());
    // While it comes nothing else is taken, in the night neither.
    w.has(&[TWO]);
    w.state.file_rules.work().await.unwrap();
    assert_eq!(w.night().await, []);
    assert_eq!(w.fetched(), ONE);

    let new = spoken(&film(&w, "other", "1920x1080", "y"), &["eng"]);
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &new);
    w.import(download).await.unwrap();
    assert!(same(&w.there(), &new));
    let kept = w.films().1;
    assert!(kept.len() == 1 && same(&std::fs::read(&kept[0]).unwrap(), &there), "{kept:?}");
    w.state.file_rules.work().await.unwrap();
    assert_eq!(w.resolution(), "The file was replaced. The old one is kept for 30 days");
    assert_eq!(w.says(), "");
    assert_eq!(w.told(2)[0], "There is another copy of Made Up Film now");
    assert_eq!(w.told(1)[0], "There is another copy of Made Up Film now");
    // It is over.
    w.state.file_rules.work().await.unwrap();
    assert_eq!((w.fetched().as_str(), w.told(1).len()), (ONE, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_another_release_the_reported_file_stays_and_the_night_looks_again() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.reported(&["eng"]).await;
    w.has(&[HERE]);
    w.replace();
    w.state.file_rules.work().await.unwrap();
    let nothing = "No other release was found. The file stays, and AlphaReign looks again once a day";
    assert_eq!((w.resolution().as_str(), w.says()), (nothing, format!("{nothing}.")));
    assert!(same(&w.there(), &there));
    assert!(w.told(2)[0].starts_with("No other copy of Made Up Film was found."));
    assert_eq!(w.fetched(), "");
    // Nobody is told twice, and the indexers are not asked every ten minutes.
    w.has(&[ONE]);
    w.state.file_rules.work().await.unwrap();
    assert_eq!((w.told(2).len(), w.fetched().as_str()), (2, ""));

    // Every night, first of all.
    w.has(&[HERE]);
    for _ in 0..2 {
        let night = w.night().await;
        assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("reported", "nothing"), "{night:?}");
    }
    w.has(&[ONE]);
    let night = w.night().await;
    assert_eq!((night[0].0.as_str(), night[0].1.as_str()), ("reported", "coming"), "{night:?}");
    w.state.file_rules.work().await.unwrap();
    assert!(w.says().contains("on its way"));

    // Where the night is switched off, a day must go by.
    w.run("UPDATE download SET state = 'cancelled'; DELETE FROM release");
    w.state.settings.set("nightly.enabled", json!(false)).unwrap();
    w.has(&[TWO]);
    w.state.file_rules.work().await.unwrap();
    assert_eq!(w.fetched(), ONE);
    w.run("UPDATE item SET upgrade_checked_at = upgrade_checked_at - 86401");
    w.state.file_rules.work().await.unwrap();
    assert_eq!(w.fetched(), format!("{ONE} {TWO}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_is_not_right_is_not_put_in_the_place_of_a_reported_file() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.reported(&["eng"]).await;
    w.has(&[ONE, TWO]);
    w.replace();
    w.state.file_rules.work().await.unwrap();
    let first = w.fetched();
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &broken(&spoken(&film(&w, "other", "1920x1080", "y"), &["eng"])));
    let why = w.import(download).await.unwrap_err();
    assert!(why.starts_with("The new file is not right: "), "{why}");
    assert!(same(&w.there(), &there));
    // The next one that is known, at once.
    w.hours_go_by();
    w.state.file_rules.work().await.unwrap();
    assert_eq!(w.fetched(), format!("{first} {}", if first == ONE { TWO } else { ONE }));
    // One that lacks the title's own sound is not right either.
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &spoken(&film(&w, "other", "1920x1080", "y"), &["ger"]));
    let why = w.import(download).await.unwrap_err();
    assert_eq!(why, "It has no sound in English, which the file there has.");
    assert!(same(&w.there(), &there) && w.films().1.is_empty());

    // A third, and then a person has to say how it goes on.
    w.hours_go_by();
    w.has(&["Made.Up.Film.2020.1080p.WEB-DL.H.264-THREE", "Made.Up.Film.2020.1080p.WEB-DL.H.264-FOUR"]);
    w.state.file_rules.work().await.unwrap();
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &spoken(&film(&w, "other", "1920x1080", "y"), &["ger"]));
    w.import(download).await.unwrap_err();
    w.hours_go_by();
    w.state.file_rules.work().await.unwrap();
    assert!(w.says().starts_with("A problem was reported. The file stays. Three "), "{}", w.says());
    assert_eq!(w.number("SELECT count(*) FROM download WHERE wish = 'reported'"), 3);
    assert!(w.resolution().starts_with("No other release was found."));
    assert!(same(&w.there(), &there));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_language_or_length_of_a_reported_file_does_not_hold_the_right_one() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    // It is a dub nobody asked for, and longer than the film is.
    let there = w.reported(&["ger"]).await;
    w.run("UPDATE title SET runtime_minutes = 1 WHERE id = 1; UPDATE item SET runtime_minutes = NULL");
    w.run("UPDATE media_facts SET facts = json_set(facts, '$.duration', 9000.0)");
    w.has(&[ONE]);
    w.replace();
    w.state.file_rules.work().await.unwrap();
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &spoken(&film(&w, "other", "1920x1080", "y"), &["eng"]));
    // Measured with the film's own length, and not with that of the wrong file.
    let why = w.import(download).await.unwrap_err();
    assert!(why.ends_with("and it should have 1:00."), "{why}");
    assert!(same(&w.there(), &there));

    w.run("UPDATE title SET runtime_minutes = NULL WHERE id = 1; UPDATE media_facts SET facts = json_set(facts, '$.duration', 1.0)");
    w.hours_go_by();
    w.has(&[TWO]);
    w.state.file_rules.work().await.unwrap();
    let new = spoken(&film(&w, "other", "1920x1080", "y"), &["eng"]);
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &new);
    w.import(download).await.unwrap();
    assert!(same(&w.there(), &new));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reported_file_that_is_good_enough_after_all_stays() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.reported(&["eng"]).await;
    w.has(&[ONE]);
    w.replace();
    w.state.file_rules.work().await.unwrap();
    let download = w.number("SELECT max(id) FROM download");
    w.arrived(download, &spoken(&film(&w, "other", "1920x1080", "y"), &["eng"]));
    w.state.file_rules.set_good_enough(1, true).unwrap();
    assert_eq!(w.import(download).await.unwrap_err(), "not wanted");
    assert!(same(&w.there(), &there));
    w.state.file_rules.work().await.unwrap();
    assert!(w.resolution().starts_with("Nothing else is looked for"));
    assert_eq!((w.says().as_str(), w.told(2).len()), ("", 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reported_file_that_is_gone_or_watched_is_no_reason_to_fail() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let there = w.reported(&["eng"]).await;
    // With the setting on, a report alone does it, also for what was watched.
    w.state.settings.set("problems.auto_replace", json!(true)).unwrap();
    w.state.lifecycle.record_watched(1, 1, now() + 5, None).unwrap();
    w.state.lifecycle.report_problem(2, 1, "video", "").unwrap();
    w.has(&[ONE]);
    w.state.file_rules.work().await.unwrap();
    assert_eq!(w.fetched(), ONE);
    assert!(same(&w.there(), &there));
    // Another report, and the file goes by hand before an admin answers.
    w.state.settings.set("problems.auto_replace", json!(false)).unwrap();
    let problem = w.state.lifecycle.report_problem(2, 1, "other", "").unwrap();
    w.state.lifecycle.remove_file(1, 1, false, false).unwrap();
    let resolved = w.state.lifecycle.resolve_problem(problem.id, 1, "replace").unwrap();
    assert_eq!(resolved.resolution.unwrap(), "The file is gone already");
    w.state.file_rules.work().await.unwrap();
    assert!(w.text("SELECT resolution FROM problem ORDER BY id LIMIT 1").starts_with("Nothing else is looked for"));
}
