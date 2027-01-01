//! A file somebody reported, which is to be replaced: its release is not taken again, another one is looked for, and the
//! file stays until the new one is in its place (docs/nightly-search.md).

use super::*;

/// Why the release of such a file is on the blocklist. **Found again by these words**, see [`Replacing::resolution`].
pub const REPORTED: &str = "Somebody reported a problem with it";

/// How far it is, as the report says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replacing {
    Looking,
    /// Nothing was found. The file stays.
    Nothing,
    Replaced,
    /// A person ended it, or the file is not needed any more.
    Ended,
}

impl Replacing {
    /// What the report says. **The words of `Looking` and `Nothing` are how an open case is found again in the database**
    /// (`problem.resolution`), and so is [`REPORTED`] in `blocklist.reason`. Whoever changes one of them has to add a migration that
    /// writes the new words over the old ones in those columns, or every open case is forgotten without a sign: nothing
    /// is looked for any more, and nobody is told. The test `the_words_an_open_case_is_found_by` holds them.
    pub fn resolution(self) -> &'static str {
        match self {
            Replacing::Looking => "AlphaReign is looking for another release. The file stays until the new one is here",
            Replacing::Nothing => "No other release was found. The file stays, and AlphaReign looks again once a day",
            Replacing::Replaced => "The file was replaced. The old one is kept for 30 days",
            Replacing::Ended => "Nothing else is looked for: the file is good enough, was watched, or is gone",
        }
    }
}

/// A release's name without what differs between indexers: dots or blanks, capital letters.
pub fn name_key(title: &str) -> String {
    title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

impl Lifecycle {
    /// The release of the file an item has, or the file's own name when that is not known.
    fn name_of_file(&self, item_id: i64) -> LifecycleResult<Option<String>> {
        let row: Option<(Option<String>, String)> = self
            .db
            .read()?
            .query_row(
                "SELECT release_name, path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL ORDER BY id DESC LIMIT 1",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(release, path)| {
            release.unwrap_or_else(|| {
                Path::new(&path).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or(path)
            })
        }))
    }

    /// Whether the file an item has is one that was reported and is to be replaced: it is of that release, or was there
    /// before the report.
    pub fn is_reported(&self, item_id: i64) -> LifecycleResult<bool> {
        let Some(name) = self.name_of_file(item_id)? else { return Ok(false) };
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM blocklist WHERE item_id = ?1 AND reason = ?3
                              AND (rule_key = ?2 OR at > (SELECT max(added_at) FROM media_file
                                                           WHERE item_id = ?1 AND deleted_at IS NULL)))",
            params![item_id, name_key(&name), REPORTED],
            |r| r.get(0),
        )?)
    }

    /// Have the file of a movie or an episode replaced. Nothing is deleted.
    pub(super) fn replace_reported(&self, item_id: i64) -> LifecycleResult<()> {
        let item = self.item(item_id)?;
        if hands_off::item(&self.db, item_id)? {
            return Err(LifecycleError::Invalid(hands_off::reason(&item.title_name)));
        }
        let Some(name) = self.name_of_file(item_id)? else { return Ok(()) };
        {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol, rule_key)
                 SELECT ?1, coalesce((SELECT guid FROM release WHERE item_id = ?1 AND title = ?2 LIMIT 1), ''), ?2, ?3, ?4,
                        (SELECT protocol FROM release WHERE item_id = ?1 AND title = ?2 LIMIT 1), ?5
                  WHERE NOT EXISTS (SELECT 1 FROM blocklist WHERE item_id = ?1 AND rule_key = ?5 AND reason = ?3)",
                params![item_id, name, REPORTED, now(), name_key(&name)],
            )?;
            tx.execute(
                "UPDATE release SET rejected_reason = ?1 WHERE item_id = ?2 AND title = ?3",
                params![format!("It is on the blocklist: {REPORTED}"), item_id, name],
            )?;
            // It was good enough until now.
            tx.execute("UPDATE item SET good_enough = 0 WHERE id = ?1", [item_id])?;
            tx.commit()?;
        }
        // One that was watched and about to go stays until the new one is here, too.
        self.transition(item_id, ItemState::OnDisk, Some(&format!("{}.", Replacing::Looking.resolution())))?;
        Ok(())
    }

    /// The items whose file was reported and is not replaced yet, with how far each is, and since when.
    pub fn being_replaced(&self) -> LifecycleResult<Vec<(i64, Replacing, i64)>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT item_id, max(resolution = ?1), max(resolved_at) FROM problem
              WHERE state = 'resolved' AND resolution IN (?1, ?2) GROUP BY item_id ORDER BY item_id",
        )?;
        let both = [Replacing::Looking.resolution(), Replacing::Nothing.resolution()];
        let rows = stmt.query_map(both, |r| {
            Ok((r.get(0)?, if r.get(1)? { Replacing::Looking } else { Replacing::Nothing }, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Note how far the replacing of an item's file is, and tell those who reported it and the admin who wanted it.
    pub fn note_replacing(&self, item_id: i64, now_is: Replacing) -> LifecycleResult<()> {
        let both = [Replacing::Looking.resolution(), Replacing::Nothing.resolution()];
        let (people, problem): (Vec<i64>, Option<i64>) = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id, user_id, resolved_by FROM problem
                  WHERE item_id = ?1 AND state = 'resolved' AND resolution IN (?2, ?3) AND resolution != ?4",
            )?;
            let rows: Vec<(i64, i64, Option<i64>)> = stmt
                .query_map(params![item_id, both[0], both[1], now_is.resolution()], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut people: Vec<i64> = rows.iter().flat_map(|(_, by, admin)| [Some(*by), *admin]).flatten().collect();
            people.sort_unstable();
            people.dedup();
            (people, rows.first().map(|row| row.0))
        };
        let detail = match now_is {
            Replacing::Looking | Replacing::Nothing => Some(format!("{}.", now_is.resolution())),
            Replacing::Replaced | Replacing::Ended => None,
        };
        self.say_of_file(item_id, detail.as_deref())?;
        let Some(problem) = problem else { return Ok(()) };
        let problem = self.problem(problem)?;
        self.db.write().execute(
            "UPDATE problem SET resolution = ?1 WHERE item_id = ?2 AND state = 'resolved' AND resolution IN (?3, ?4)",
            params![now_is.resolution(), item_id, both[0], both[1]],
        )?;
        let message = match now_is {
            Replacing::Nothing => format!(
                "No other copy of {} was found. The file stays, and AlphaReign looks again once a day",
                problem.item_name
            ),
            Replacing::Replaced => format!("There is another copy of {} now", problem.item_name),
            Replacing::Looking | Replacing::Ended => return Ok(()),
        };
        for user in people {
            self.tell(user, "problem", Some(problem.title_id), &message)?;
        }
        Ok(())
    }

    /// What the page says of an item that has a file.
    pub fn say_of_file(&self, item_id: i64, detail: Option<&str>) -> LifecycleResult<()> {
        self.db.write().execute(
            "UPDATE item SET state_detail = ?1 WHERE id = ?2 AND state = 'on_disk' AND state_detail IS NOT ?1",
            params![detail, item_id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_an_open_case_is_found_by() {
        let change = "these words are in databases: add a migration that writes the new ones over the old ones \
                      (problem.resolution, blocklist.reason), and only then change them here";
        assert_eq!(
            Replacing::Looking.resolution(),
            "AlphaReign is looking for another release. The file stays until the new one is here",
            "{change}"
        );
        assert_eq!(
            Replacing::Nothing.resolution(),
            "No other release was found. The file stays, and AlphaReign looks again once a day",
            "{change}"
        );
        assert_eq!(REPORTED, "Somebody reported a problem with it", "{change}");
    }
}
