//! What the old apps said, and the rules of AlphaReign a list was made with (docs/takeover.md, part 3).
//!
//! Before the Go somebody tells the old app to look after nothing any more. What it looked out for would be lost by
//! that, so the first answer is remembered.

use std::collections::{BTreeMap, HashMap};

use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{Db, Settings, now};
use ar_sources::AppTitle;

use crate::TakeoverResult;
use crate::list::AppRead;

/// The ids of a title at an app, to find it again.
type Key = (bool, Option<i64>, Option<i64>, Option<String>);

fn key(title: &AppTitle) -> Key {
    (title.series, title.tmdb, title.tvdb, title.imdb.clone())
}

/// What an app said last, with the time. Everything in it counts as let go: nobody knows what it does now.
pub fn remembered(db: &Db, source_id: i64) -> TakeoverResult<Option<(i64, AppRead)>> {
    let row: Option<(i64, String)> = db
        .read()?
        .query_row("SELECT at, said FROM takeover_app WHERE source_id = ?1", [source_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    Ok(row.and_then(|(at, said)| {
        let mut app: AppRead = serde_json::from_str(&said).ok()?;
        app.let_go = (0..app.titles.len()).collect();
        Some((at, app))
    }))
}

/// Put what an app looked out for before beside what it says now, and keep both for the next time.
pub fn remember(db: &Db, mut read: AppRead) -> TakeoverResult<AppRead> {
    if let Some((_, before)) = remembered(db, read.id)? {
        let mut known: HashMap<Key, AppTitle> = before.titles.into_iter().map(|t| (key(&t), t)).collect();
        for (at, title) in read.titles.iter_mut().enumerate() {
            if let Some(old) = known.remove(&key(title))
                && old.monitored
                && !title.monitored
            {
                title.monitored = true;
                title.seasons = old.seasons;
                title.season_count = old.season_count;
                read.let_go.push(at);
            }
        }
        // Taken out of the app altogether, which is another way to stop it. Its files are still here.
        let mut gone: Vec<AppTitle> = known.into_values().collect();
        gone.sort_by(|a, b| a.name.cmp(&b.name));
        for title in gone {
            read.let_go.push(read.titles.len());
            read.titles.push(title);
        }
        for profile in before.rules.profiles {
            if !read.rules.profiles.iter().any(|p| p.id == profile.id) {
                read.rules.profiles.push(profile);
            }
        }
    }
    db.write().execute(
        "INSERT INTO takeover_app (source_id, at, said) VALUES (?1, ?2, ?3)
         ON CONFLICT (source_id) DO UPDATE SET at = excluded.at, said = excluded.said",
        params![read.id, now(), serde_json::to_string(&read).unwrap_or_default()],
    )?;
    Ok(read)
}

/// A rule of AlphaReign: what it is, in words, and how it stands.
type Standing = BTreeMap<String, (String, String)>;

/// Every rule that decides what becomes of a file.
pub fn standing(db: &Db, settings: &Settings) -> TakeoverResult<Standing> {
    let mut all = Standing::new();
    {
        let conn = db.read()?;
        for (about, sql) in [
            (
                "The library",
                "SELECT 'library:' || id, name, json_array(folder, retention, quality_profile_id, preferences, required,
                        forbidden, same_group, season_folders, by_season, convert, keep_ahead) FROM library",
            ),
            (
                "The quality profile",
                "SELECT 'profile:' || id, name, json_array(qualities, cutoff, upgrades_allowed, min_format_score, format_scores)
                   FROM quality_profile",
            ),
            (
                "The rule for files",
                "SELECT 'rule:' || id, name, json_array(condition, value, action, profile_id) FROM file_rule WHERE enabled = 1",
            ),
        ] {
            let mut stmt = conn.prepare(sql)?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                all.insert(r.get(0)?, (format!("{about} {}", r.get::<_, String>(1)?), r.get(2)?));
            }
        }
    }
    for (name, words) in [
        ("jit.enabled", "Just-in-time"),
        ("jit.delete_delay_hours", "The delay before a watched file goes"),
        ("storage.budget_gb", "The most room for the libraries"),
        ("storage.min_free_gb", "The room that is kept free"),
    ] {
        let value = settings.get(name).map(|value| value.to_string()).unwrap_or_default();
        all.insert(format!("setting:{name}"), (words.into(), value));
    }
    Ok(all)
}

/// Which rule is different from when the list was made, in words. New libraries and profiles change nothing for the
/// files of a list: the takeover itself makes profiles.
pub fn changed(then: &Standing, now: &Standing) -> Option<String> {
    for (key, (words, value)) in then {
        match now.get(key) {
            None => return Some(format!("{words} is not there any more.")),
            Some((_, is)) if is != value => return Some(format!("{words} was changed.")),
            Some(_) => {}
        }
    }
    let new = now.iter().find(|(key, _)| key.starts_with("rule:") && !then.contains_key(*key));
    new.map(|(_, (words, _))| format!("{words} is new."))
}
