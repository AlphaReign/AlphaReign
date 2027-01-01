//! Another file in the place of one that somebody reported (docs/nightly-search.md). The search begins at once, and the
//! night goes on with it.

use ar_indexers::SearchOutcome;
use ar_indexers::night::{NOT_ASKED, NOT_REACHED, Wish};
use ar_lifecycle::Replacing;

use super::*;

/// Where no night looks again, a file for which nothing was found is looked for after so long.
const AGAIN_SECS: i64 = 86_400;

/// So long it is tried again every few minutes when no indexer could be asked.
const ASKS_ON_SECS: i64 = 3_600;

const COMING: &str = "A problem was reported. Another release is on its way, and the file stays until it is here.";

impl FileRules {
    /// The reported files that are still to be replaced: what the night looks for first.
    pub(super) fn reported_files(&self) -> RuleResult<Vec<i64>> {
        let mut files = Vec::new();
        for (item, _, _) in self.lifecycle.being_replaced()? {
            if self.is_to_be_replaced(item)? {
                files.push(item);
            }
        }
        Ok(files)
    }

    /// Whether the file of an item was reported, and nobody said since then that it may stay.
    pub(super) fn is_to_be_replaced(&self, item_id: i64) -> RuleResult<bool> {
        let sql = "SELECT state = 'on_disk' AND good_enough = 0 FROM item WHERE id = ?1";
        let waits: bool = self.db.read()?.query_row(sql, [item_id], |r| r.get(0)).optional()?.unwrap_or(false);
        Ok(waits && self.lifecycle.is_reported(item_id)?)
    }

    /// Go on with every reported file: look for another release, or the next one when the last was not right, and say
    /// how it is. How many were taken.
    pub(super) async fn replace_reported(&self) -> RuleResult<usize> {
        let mut taken = 0;
        for (item, how, since) in self.lifecycle.being_replaced()? {
            match self.go_on_replacing(item, how, since).await {
                Ok(grabbed) => taken += usize::from(grabbed),
                Err(error) => tracing::warn!(item, %error, "no other release could be looked for"),
            }
        }
        Ok(taken)
    }

    async fn go_on_replacing(&self, item: i64, how: Replacing, since: i64) -> RuleResult<bool> {
        if !self.is_to_be_replaced(item)? {
            let (there, replaced): (bool, bool) = self.db.read()?.query_row(
                "SELECT i.state IN ('on_disk', 'watched'), i.good_enough = 0
                        AND EXISTS (SELECT 1 FROM blocklist b WHERE b.item_id = i.id AND b.reason = ?2)
                   FROM item i WHERE i.id = ?1",
                params![item, ar_lifecycle::REPORTED],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let replaced = there && replaced && !self.lifecycle.is_reported(item)?;
            self.lifecycle.note_replacing(item, if replaced { Replacing::Replaced } else { Replacing::Ended })?;
            return Ok(false);
        }
        if self.indexers.has_open_download(item)? {
            self.lifecycle.say_of_file(item, Some(COMING))?;
            return Ok(false);
        }
        // Why it waits, where only a person can go on, or some hours must pass.
        let waits = self.indexers.may_better_for(item, true)?;
        let (at_night, looked): (bool, i64) = self.db.read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM night_run r JOIN night_item n ON n.run_id = r.id
                             WHERE r.finished_at IS NULL AND n.item_id = ?1 AND n.state = 'planned'),
                    (SELECT coalesce(upgrade_checked_at, 0) FROM item WHERE id = ?1)",
            [item],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let settings = self.streaming.settings();
        let nights = settings.get_bool("nightly.enabled") && settings.get_bool("nightly.files");
        let rests = how == Replacing::Nothing && (nights || looked > now() - AGAIN_SECS);
        if waits.is_some() || at_night || rests {
            if how == Replacing::Looking && waits.is_some_and(|why| why.starts_with("Three")) {
                self.lifecycle.note_replacing(item, Replacing::Nothing)?;
            }
            let detail = match waits {
                Some(why) => format!("A problem was reported. The file stays. {why}"),
                None => format!("{}.", how.resolution()),
            };
            self.lifecycle.say_of_file(item, Some(&detail))?;
            return Ok(false);
        }
        let has_dub = self.has_wanted_dub(item)?;
        // After one that was not right the next best is mostly known.
        let found = if how == Replacing::Looking && looked >= since {
            self.indexers.next_better(item, Wish::Reported, has_dub, None).await?
        } else {
            self.indexers.search_better(item, Wish::Reported, has_dub, None).await?
        };
        match found {
            Ok(SearchOutcome::Grabbed { .. }) => {
                self.lifecycle.say_of_file(item, Some(COMING))?;
                Ok(true)
            }
            Ok(_) => Ok(false),
            // The indexers may be back soon.
            Err(why) if (why == NOT_ASKED || why == NOT_REACHED) && since > now() - ASKS_ON_SECS => Ok(false),
            Err(why) => {
                tracing::info!(item, %why, "no other release was found for a reported file, which stays");
                self.lifecycle.note_replacing(item, Replacing::Nothing)?;
                Ok(false)
            }
        }
    }
}
