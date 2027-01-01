//! How many better files a night may bring, and what happens to the places of a download that failed (docs/nightly-search.md).

use super::*;

/// Of the room that is free beside everything else, so much may go to better files in one night: one part in ten. What they
/// replace is kept for 30 days, so all of it is taken beside the old files.
const PART_OF_THE_ROOM: i64 = 10;
/// A night may go over the setting with whole seasons, and with so many at most.
const MOST_SEASONS: i64 = 3;
/// So large is a file when nothing is known of any.
const USUAL_BYTES: i64 = 2_000_000_000;
/// The pace is that of so many downloads, the latest that came.
const LATEST_DOWNLOADS: i64 = 20;

/// A download of a night that failed, and why.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FailedRelease {
    pub release: String,
    pub why: String,
}

/// What the number of places follows from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Because {
    /// The setting.
    Files,
    /// The free room on the disk.
    Room,
    /// The hours that are left, at the pace of the last downloads.
    Time,
}

impl Because {
    fn as_str(self) -> &'static str {
        match self {
            Because::Files => "files",
            Because::Room => "room",
            Because::Time => "time",
        }
    }
}

/// The places of a night, as they are for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Places {
    /// How many better files may come in all, and why not more.
    pub most: i64,
    pub because: Because,
    /// How many came or are on their way. A season pack counts with every file it is to replace.
    came: i64,
    /// Season packs among them, and files that came one by one.
    packs: i64,
    singles: i64,
}

impl Places {
    pub fn are_taken(&self) -> bool {
        self.came >= self.most
    }

    /// Why a file is left out when they are taken.
    pub fn why_taken(&self) -> String {
        match self.because {
            Because::Files => enough_for_one_night(self.most),
            Because::Room => {
                "Better files take at most a tenth of the free room in one night. It is looked for the next night."
                    .into()
            }
            Because::Time => {
                "What is coming already takes the hours that are left. It is looked for the next night.".into()
            }
        }
    }

    /// How many files a season pack may bring; none for any number.
    pub fn for_a_pack(&self) -> Option<usize> {
        let whole_seasons = self.because == Because::Files && self.singles == 0 && self.packs < MOST_SEASONS;
        // The first of a night may be a season of any length.
        (self.came > 0 && !whole_seasons).then(|| (self.most - self.came).max(0) as usize)
    }
}

/// How many files there is place for: no more than `setting`, and each of the others when it is known, in files.
fn places(setting: i64, by_room: Option<i64>, by_time: Option<i64>) -> (i64, Because) {
    let mut out = (setting, Because::Files);
    for (number, because) in [(by_room, Because::Room), (by_time.map(|n| n.max(1)), Because::Time)] {
        if let Some(number) = number.filter(|number| *number < out.0) {
            out = (number, because);
        }
    }
    out
}

/// Bytes a second over downloads that ran from and to these times, which may have run at the same time.
fn pace(mut runs: Vec<(i64, i64, i64)>) -> Option<f64> {
    runs.sort_unstable();
    let (mut bytes, mut seconds, mut until) = (0, 0, i64::MIN);
    for (from, to, size) in runs {
        bytes += size;
        seconds += (to - from.max(until)).max(0);
        until = until.max(to);
    }
    (bytes > 0 && seconds > 0).then_some(bytes as f64 / seconds as f64)
}

/// What came tonight to better a file and did not fail.
const CAME: &str = "
    SELECT n.item_id, n.download_id, EXISTS (SELECT 1 FROM pack_item p WHERE p.download_id = n.download_id) AS pack
      FROM night_item n JOIN download d ON d.id = n.download_id
     WHERE n.run_id = ?1 AND n.state = 'found' AND n.why != 'missing' AND d.state NOT IN ('failed', 'cancelled')";

impl FileRules {
    /// The places of a night that began at `since`, for the file of an item. The report says them too.
    pub(super) fn places(&self, run: i64, since: i64, item: i64) -> RuleResult<Places> {
        let conn = self.db.read()?;
        let (singles, packs, in_packs, tonight): (i64, i64, i64, i64) = conn.query_row(
            &format!(
                "WITH came AS ({CAME})
                 SELECT (SELECT count(DISTINCT item_id) FROM came WHERE NOT pack),
                        (SELECT count(DISTINCT download_id) FROM came WHERE pack),
                        (SELECT count(DISTINCT p.item_id) FROM pack_item p
                          WHERE p.download_id IN (SELECT download_id FROM came) AND p.refused IS NULL),
                        (SELECT coalesce(sum(total_bytes), 0) FROM download WHERE id IN (SELECT download_id FROM came))"
            ),
            [run],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let came = singles + in_packs;
        // The files of tonight's plan, or those that came when they are larger.
        let there: Option<f64> = conn.query_row(
            "SELECT avg(f.size_bytes) FROM night_item n JOIN media_file f ON f.item_id = n.item_id AND f.deleted_at IS NULL
              WHERE n.run_id = ?1 AND n.why != 'missing'",
            [run],
            |r| r.get(0),
        )?;
        let each = there.filter(|size| *size >= 1.0).map_or(USUAL_BYTES, |size| size as i64);
        let each = if came > 0 { each.max(tonight / came) } else { each };
        let (library, to_come): (Option<i64>, i64) = conn.query_row(
            "SELECT (SELECT t.library_id FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1),
                    (SELECT coalesce(sum(max(total_bytes - done_bytes, 0)), 0) FROM download
                      WHERE state NOT IN ('imported', 'failed', 'cancelled'))",
            [item],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let latest: Vec<(i64, i64, i64)> = conn
            .prepare(
                "SELECT started_at, finished_at, total_bytes FROM download
                  WHERE state = 'imported' AND finished_at > started_at AND total_bytes > 0 ORDER BY finished_at DESC LIMIT ?1",
            )?
            .query_map([LATEST_DOWNLOADS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        drop(conn);
        let more = |bytes: i64| came + bytes.max(0) / each;
        let free = match (&self.free, library) {
            (Some(free), _) => free(),
            (None, Some(library)) => self.lifecycle.free_beside_kept_files(library)?,
            (None, None) => None,
        };
        let by_room = free.map(|free| more(free.saturating_add(tonight) / PART_OF_THE_ROOM - tonight));
        let left = (since + NIGHT_SECS - now()).max(0) as f64;
        let by_time = pace(latest).map(|pace| more((pace * left) as i64 - to_come));
        let setting = self.streaming.settings().get_int("nightly.most_files");
        let (most, because) = places(setting, by_room, by_time);
        self.db.write().execute(
            "UPDATE night_run SET most = ?1, most_why = ?2 WHERE id = ?3 AND (most IS NOT ?1 OR most_why IS NOT ?2)",
            params![most, because.as_str(), run],
        )?;
        Ok(Places { most, because, came, packs, singles })
    }

    /// Note which downloads of a night failed since the last look. Their places go to others: each of their episodes is looked
    /// for again, first of all, and then what was left out because there was no place. Returns whether places were given back.
    pub(super) fn give_back(&self, run: i64) -> RuleResult<bool> {
        struct Failed {
            item: i64,
            missing: bool,
            download: i64,
            release: String,
            stopped: bool,
            why: String,
        }
        let failed: Vec<Failed> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT n.item_id, n.why = 'missing', d.id, d.name, d.state = 'cancelled' AND p.refused IS NULL,
                        coalesce(p.refused, d.error, '')
                   FROM night_item n JOIN download d ON d.id = n.download_id
                   LEFT JOIN pack_item p ON p.download_id = d.id AND p.item_id = n.item_id
                  WHERE n.run_id = ?1 AND n.state = 'found' AND (d.state IN ('failed', 'cancelled') OR p.refused IS NOT NULL)
                    AND NOT EXISTS (SELECT 1 FROM night_failed f
                                     WHERE f.run_id = n.run_id AND f.item_id = n.item_id AND f.download_id = d.id)
                  ORDER BY n.place",
            )?;
            stmt.query_map([run], |r| {
                Ok(Failed {
                    item: r.get(0)?,
                    missing: r.get(1)?,
                    download: r.get(2)?,
                    release: r.get(3)?,
                    stopped: r.get(4)?,
                    why: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        if failed.is_empty() {
            return Ok(false);
        }
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        let first: i64 =
            tx.query_row("SELECT coalesce(min(place), 0) FROM night_item WHERE run_id = ?1", [run], |r| r.get(0))?;
        let before = first - failed.len() as i64;
        for (n, f) in failed.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO night_failed (run_id, item_id, download_id, release, why, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![run, f.item, f.download, f.release, f.why, now()],
            )?;
            if f.missing {
                // The next release was taken at once, as by day: the row goes with it.
                tx.execute(
                    "UPDATE night_item SET download_id = coalesce(
                            (SELECT max(d.id) FROM download d WHERE d.item_id = ?2 AND d.id > ?3),
                            (SELECT pack_download_id FROM item WHERE id = ?2), ?3)
                      WHERE run_id = ?1 AND item_id = ?2",
                    params![run, f.item, f.download],
                )?;
            } else if !f.stopped {
                tx.execute(
                    "UPDATE night_item SET state = 'planned', detail = NULL, download_id = NULL, place = ?3
                      WHERE run_id = ?1 AND item_id = ?2",
                    params![run, f.item, before + n as i64],
                )?;
            }
        }
        let places = failed.iter().any(|f| !f.missing);
        if places {
            tx.execute(
                "UPDATE night_item SET state = 'planned', detail = NULL, no_place = 0 WHERE run_id = ?1 AND no_place = 1",
                [run],
            )?;
        }
        tx.commit()?;
        Ok(places)
    }

    /// A night that had looked for everything goes on when a download failed since, as long as its hours last.
    pub(super) fn reopen(&self) -> RuleResult<bool> {
        let last: Option<(i64, i64, Option<String>)> = self
            .db
            .read()?
            .query_row("SELECT id, started_at, ended FROM night_run ORDER BY id DESC LIMIT 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((run, since, ended)) = last else { return Ok(false) };
        if ended.as_deref() == Some("time") || now() >= since + NIGHT_SECS {
            return Ok(false);
        }
        if !self.streaming.settings().get_bool("nightly.files") || !self.give_back(run)? {
            return Ok(false);
        }
        self.db.write().execute("UPDATE night_run SET finished_at = NULL, ended = NULL WHERE id = ?1", [run])?;
        tracing::info!(run, "the search of the night goes on: a download failed");
        Ok(true)
    }

    /// Whether a download for this item failed in this night.
    pub(super) fn failed_tonight(&self, run: i64, item: i64) -> RuleResult<bool> {
        let sql = "SELECT EXISTS(SELECT 1 FROM night_failed WHERE run_id = ?1 AND item_id = ?2)";
        Ok(self.db.read()?.query_row(sql, [run, item], |r| r.get(0))?)
    }

    /// The downloads of a night that failed, by item, the first one first. Not the one a row still names itself.
    pub(super) fn failures(&self, run: i64) -> RuleResult<HashMap<i64, Vec<FailedRelease>>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT f.item_id, f.release, f.why FROM night_failed f JOIN night_item n ON n.run_id = f.run_id AND n.item_id = f.item_id
              WHERE f.run_id = ?1 AND n.download_id IS NOT f.download_id ORDER BY f.download_id",
        )?;
        let mut out: HashMap<i64, Vec<FailedRelease>> = HashMap::new();
        let mut rows = stmt.query([run])?;
        while let Some(r) = rows.next()? {
            out.entry(r.get(0)?).or_default().push(FailedRelease { release: r.get(1)?, why: r.get(2)? });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smallest_number_counts_and_says_why() {
        assert_eq!(places(60, None, None), (60, Because::Files));
        assert_eq!(places(60, Some(200), Some(90)), (60, Because::Files));
        assert_eq!(places(60, Some(12), Some(90)), (12, Because::Room));
        assert_eq!(places(60, Some(12), Some(4)), (4, Because::Time));
        // A full disk takes nothing; a slow line still one.
        assert_eq!(places(60, Some(0), Some(9)), (0, Because::Room));
        assert_eq!(places(60, None, Some(0)), (1, Because::Time));
    }

    #[test]
    fn a_night_takes_three_whole_seasons_or_as_many_files_as_the_setting_says() {
        let of = |came, packs, singles, because| Places { most: 60, because, came, packs, singles };
        assert_eq!(of(0, 0, 0, Because::Room).for_a_pack(), None, "the first may be of any length");
        assert_eq!(of(50, 2, 0, Because::Files).for_a_pack(), None);
        assert_eq!(of(50, 3, 0, Because::Files).for_a_pack(), Some(10));
        assert_eq!(of(50, 1, 2, Because::Files).for_a_pack(), Some(10));
        assert_eq!(of(50, 1, 0, Because::Room).for_a_pack(), Some(10));
        assert!(of(60, 1, 0, Because::Files).are_taken() && !of(59, 1, 0, Because::Files).are_taken());
    }

    #[test]
    fn downloads_at_the_same_time_are_one_time() {
        assert_eq!(pace(vec![]), None);
        assert_eq!(pace(vec![(0, 10, 100), (20, 30, 100)]), Some(10.0));
        assert_eq!(pace(vec![(0, 10, 100), (0, 10, 100), (5, 20, 200)]), Some(20.0));
    }
}
