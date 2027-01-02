//! The searches of the night, and the release that betters a file on disk (docs/nightly-search.md).

use std::collections::HashSet;

use ar_parser::language::{Dubs, says_two_sounds};

use super::*;
use crate::codec::{Codec, asks_for_av1, liking, taken_although};
use crate::dub_pack::DubSeason;

/// What a file on disk lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    /// The dub beside the original sound.
    Dub,
    /// Something of the preferred list, or a required word.
    Words,
    Quality,
    /// It is of another release group than its season.
    Group,
    /// It has the dub, in AV1, which the server has to convert for most players: the same in H.265 or H.264.
    Codec,
    /// Somebody reported a problem with it: another release that is as good.
    Reported,
}

const WISHES: [Wish; 6] = [Wish::Dub, Wish::Words, Wish::Quality, Wish::Group, Wish::Codec, Wish::Reported];

impl Wish {
    pub fn as_str(self) -> &'static str {
        match self {
            Wish::Dub => "dub",
            Wish::Words => "words",
            Wish::Quality => "quality",
            Wish::Group => "group",
            Wish::Codec => "codec",
            Wish::Reported => "reported",
        }
    }

    pub fn of(text: &str) -> Option<Wish> {
        WISHES.into_iter().find(|w| w.as_str() == text)
    }
}

/// A release that is better than the file there, and how its download is told of.
pub(super) struct Better {
    pub release: Release,
    pub wish: Wish,
    pub message: String,
    /// Why this one and not another, in a sentence, where the codec or the size decided.
    pub why: Option<String>,
    /// It is a season pack, for the dub of these episodes.
    pub season: Option<DubSeason>,
}

/// Downloads that may come to better one file, and within how long.
pub(super) const MOST_DOWNLOADS: i64 = 3;
pub(super) const DOWNLOADS_WITHIN_SECS: i64 = 30 * 86_400;

/// Whether a release says that it is dubbed, and not that it has the original sound too.
pub fn only_dubbed(name: &str) -> bool {
    preferences::matches("Dubbed | English Dub", name) && !says_two_sounds(name)
}

/// Why nothing was taken, when a season pack was there that would bring more files than the night has left.
pub const PACK_ANOTHER_NIGHT: &str =
    "A season pack has it. With all its files it is too much after what came tonight; it goes first the next night.";

pub const NOT_ASKED: &str = "No indexer could be asked.";
/// Why nothing was looked for: each indexer that could be asked had reached its limit.
pub const NOT_REACHED: &str = "The indexers' limit for the night was reached; it goes first the next night.";

/// Whether a file came from a release that has something of the preferred list and every required word. The dub
/// is not asked for here: a file's own sound tracks say that better than its name.
fn has_the_words(preferred: &[String], required: &[String], name: &str) -> bool {
    let other = |entry: &&String| !ar_catalog::asks_for_dub(entry);
    let mut liked = preferred.iter().filter(other).peekable();
    let none_asked = liked.peek().is_none();
    (none_asked || liked.any(|entry| preferences::matches(entry, name)))
        && required.iter().filter(other).all(|entry| preferences::matches(entry, name))
}

impl Indexers {
    /// The same indexers for the searches of a night that began at `since`.
    pub fn at_night(&self, since: i64) -> Self {
        Self { night_since: Some(since), ..self.clone() }
    }

    /// How many more calls an indexer may be sent: today, and in this night. None: any number.
    pub(super) fn calls_left(&self, indexer: &Indexer) -> IndexerResult<Option<i64>> {
        let today = indexer.daily_limit.map(|limit| limit - indexer.calls_today);
        let Some(since) = self.night_since else { return Ok(today) };
        let (tonight, said_enough): (i64, bool) = self.db.read()?.query_row(
            "SELECT (SELECT coalesce(sum(calls), 0) FROM indexer_query WHERE indexer_id = ?1 AND at >= ?2),
                    EXISTS (SELECT 1 FROM indexer WHERE id = ?1 AND limit_at >= ?2)",
            params![indexer.id, since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if said_enough {
            return Ok(Some(0));
        }
        Ok(Some(today.unwrap_or(i64::MAX).min(self.most_a_night(indexer) - tonight)))
    }

    /// How many calls a whole night may send to an indexer: of the ones that are on, the one that may be sent the most.
    /// None when there is none.
    pub fn calls_a_night(&self) -> IndexerResult<Option<i64>> {
        Ok(self.list()?.iter().filter(|i| i.enabled).map(|i| self.most_a_night(i)).max())
    }

    /// At most half of a day that has a limit, so that the day has the rest.
    fn most_a_night(&self, indexer: &Indexer) -> i64 {
        indexer.daily_limit.map_or_else(|| self.catalog.settings().get_int("nightly.most_calls"), |l| l / 2)
    }

    /// Whether so many more calls are more than an indexer may be sent.
    pub(super) fn is_used_up(&self, indexer: &Indexer, calls: i64) -> IndexerResult<bool> {
        Ok(self.calls_left(indexer)?.is_some_and(|left| left < calls))
    }

    /// Why no indexer can be asked now: none is set up (`indexers`), or each reached its limit (`limits`).
    pub fn why_nobody_can_be_asked(&self) -> IndexerResult<Option<&'static str>> {
        let mut why = Some("indexers");
        for indexer in self.list()?.into_iter().filter(|i| i.enabled) {
            if self.is_used_up(&indexer, 1)? {
                why = Some("limits");
            } else if indexer.disabled_until.is_none_or(|until| until <= now()) {
                return Ok(None);
            }
        }
        Ok(why)
    }

    /// Search once for an item that is missing. Its state, its next retry and the history stay as they are when
    /// nothing is found; then why.
    pub async fn search_missing(&self, item_id: i64) -> IndexerResult<Result<SearchOutcome, String>> {
        Ok(match self.search_once(item_id, 1, false).await? {
            Searched::Over(outcome) => Ok(outcome),
            Searched::Nothing { detail, .. } => Err(detail),
        })
    }

    /// Why no release is to be taken now to better the file of an item; none when one may be.
    pub fn may_better(&self, item_id: i64) -> IndexerResult<Option<&'static str>> {
        self.may_better_for(item_id, false)
    }

    /// The same. `reported`: for a file that somebody reported, of which only such tries count, and which may have been watched.
    pub fn may_better_for(&self, item_id: i64, reported: bool) -> IndexerResult<Option<&'static str>> {
        if self.lifecycle.item_state(item_id)? != ItemState::OnDisk {
            return Ok(Some("It is not on disk, or was watched."));
        }
        if hands_off::item(&self.db, item_id)? {
            return Ok(Some("It came with the import and is left alone until its takeover."));
        }
        let (enough, refused, tried): (bool, i64, i64) = self.db.read()?.query_row(
            "SELECT i.good_enough,
                    (SELECT count(*) FROM blocklist b WHERE b.item_id = i.id AND b.rule_key IS NOT NULL AND b.reason != ?4
                        AND (?3 = 0 OR b.at >= coalesce((SELECT max(at) FROM blocklist o WHERE o.item_id = i.id AND o.reason = ?4), 0))),
                    (SELECT count(*) FROM download d WHERE d.wish IS NOT NULL AND (?3 = 0 OR d.wish = 'reported') AND d.created_at > ?2
                        AND (d.item_id = i.id OR EXISTS (SELECT 1 FROM pack_item p WHERE p.download_id = d.id AND p.item_id = i.id)))
               FROM item i WHERE i.id = ?1",
            params![item_id, now() - DOWNLOADS_WITHIN_SECS, reported, ar_lifecycle::REPORTED],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(if enough {
            Some("Somebody said that the file is good enough.")
        } else if self.has_open_download(item_id)? {
            Some("A download is on its way.")
        } else if refused >= REFUSED_BY_RULES {
            // The next would most likely not be right either.
            Some("Three releases were not right. Clear them from the blocklist to go on.")
        } else if tried >= MOST_DOWNLOADS {
            Some("Three downloads in 30 days are enough; it waits.")
        } else if self.grabs_paused_until(item_id)?.is_some() {
            Some("Two downloads failed within an hour; it waits for some hours.")
        } else if !reported && self.lifecycle.everybody_has_watched(item_id)? {
            Some("Everybody who asked for it has watched it.")
        } else {
            None
        })
    }

    /// Search for a release that has what the file of an item lacks, and take it. `has_dub`:
    /// the file has the dub that is wanted, and must not lose it. `room`: how many files a season pack may
    /// bring; none for any number.
    pub async fn search_better(
        &self,
        item_id: i64,
        wish: Wish,
        has_dub: bool,
        room: Option<usize>,
    ) -> IndexerResult<Result<SearchOutcome, String>> {
        if let Some(why) = self.may_better_for(item_id, wish == Wish::Reported)? {
            return Ok(Err(why.into()));
        }
        self.db.write().execute("UPDATE item SET upgrade_checked_at = ?1 WHERE id = ?2", params![now(), item_id])?;
        let mut by_season = 0;
        if wish == Wish::Dub {
            let others = self.others_without_dub(item_id)?;
            // Where enough of its season lacks the dub, a pack is looked for first, once a day for the season.
            let turn = match self.dub_season(item_id)? {
                Some(_) => self.claim_season_search(item_id)?,
                None => SeasonTurn::Skip,
            };
            let ask = match (&turn, self.season_info(item_id)?) {
                // One search for all that lack it, once a night.
                (_, Some(info)) if !others.is_empty() && self.night_since.is_some() => {
                    Some(SeasonAsk { number: info.season, episodes: Some(others.len() + 1) })
                }
                (SeasonTurn::Search(info), _) => SeasonAsk::packs(info.season),
                _ => None,
            };
            let searched = match ask {
                Some(ask) => self.find_and_store(item_id, None, Some(ask), &others).await,
                None => Ok(Asked::default()),
            };
            if let SeasonTurn::Search(info) = &turn {
                self.season_search_done(info)?;
            }
            by_season = searched?.asked;
        }
        let Asked { found, asked, left_out, served } = self.find_and_store(item_id, None, None, &[]).await?;
        if let Some(better) = self.find_better(item_id, wish, has_dub)? {
            return self.take_with_room(item_id, &better, room);
        }
        Ok(Err(if asked + served + by_season == 0 && left_out > 0 {
            NOT_REACHED.into()
        } else if asked + served + by_season == 0 {
            NOT_ASKED.into()
        } else if found == 0 && self.releases(item_id)?.iter().all(|r| r.other_episode) {
            "The indexers have no release for it.".into()
        } else {
            match wish {
                Wish::Dub => "No release that may be taken says that it has the dub.",
                Wish::Words => "No release that may be taken has what is preferred or required.",
                Wish::Quality => "No release that may be taken has a better quality.",
                Wish::Group => "No release that may be taken is of the group of its season.",
                Wish::Reported => "No other release that may be taken is as good as the file by its name.",
                Wish::Codec => "No release in H.265 or H.264 that may be taken says that it has the dub.",
            }
            .into()
        }))
    }

    fn take_with_room(
        &self,
        item_id: i64,
        better: &Better,
        room: Option<usize>,
    ) -> IndexerResult<Result<SearchOutcome, String>> {
        if let (Some(season), Some(room)) = (&better.season, room)
            && season.lacking.len() > room
        {
            return Ok(Err(PACK_ANOTHER_NIGHT.into()));
        }
        Ok(Ok(self.start_better(item_id, better)?))
    }

    /// After a download of the night failed: take the next best release that is known, which asks nobody. Only when there is
    /// none, and the item had no search of its own in this night, is it searched for.
    pub async fn next_better(
        &self,
        item_id: i64,
        wish: Wish,
        has_dub: bool,
        room: Option<usize>,
    ) -> IndexerResult<Result<SearchOutcome, String>> {
        if let Some(why) = self.may_better_for(item_id, wish == Wish::Reported)? {
            return Ok(Err(why.into()));
        }
        if let Some(better) = self.find_better(item_id, wish, has_dub)? {
            return self.take_with_room(item_id, &better, room);
        }
        let sql = "SELECT coalesce(upgrade_checked_at, 0) FROM item WHERE id = ?1";
        let searched: i64 = self.db.read()?.query_row(sql, [item_id], |r| r.get(0))?;
        if self.night_since.is_some_and(|since| searched >= since) {
            return Ok(Err("No other release that may be taken is known.".into()));
        }
        self.search_better(item_id, wish, has_dub, room).await
    }

    /// Take the best stored release that has what the file lacks and was not tried before.
    pub fn take_better(&self, item_id: i64, wish: Wish, has_dub: bool) -> IndexerResult<Option<SearchOutcome>> {
        self.find_better(item_id, wish, has_dub)?.map(|better| self.start_better(item_id, &better)).transpose()
    }

    fn find_better(&self, item_id: i64, wish: Wish, has_dub: bool) -> IndexerResult<Option<Better>> {
        if matches!(wish, Wish::Quality | Wish::Group) {
            return self.find_upgrade(item_id, has_dub);
        }
        let (title_id, current, name): (i64, Option<String>, Option<String>) = self.db.read()?.query_row(
            "SELECT i.title_id, f.quality, f.release_name FROM item i
               JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL WHERE i.id = ?1 ORDER BY f.id DESC LIMIT 1",
            [item_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let qualities = self.catalog.effective_quality_profile(title_id)?.qualities;
        let place = |quality: Option<&str>| quality.and_then(|q| qualities.iter().position(|known| known == q));
        let (preferred, required) = self.words_of(title_id)?;
        let wants_av1 = asks_for_av1(preferred.iter().chain(&required));
        let dubs = self.dubs_of(title_id)?;
        let says_both = |name: &str| dubs.says_both(name);
        let liking = |name: &str| liking(&preferred, None, name, None, wants_av1, &dubs);
        let now_liked = liking(name.as_deref().unwrap_or(""));
        let season = if wish == Wish::Dub { self.dub_season(item_id)? } else { None };
        let mut packs = HashSet::new();
        let releases = self.releases(item_id)?;
        if let Some(season) = &season {
            for release in releases.iter().filter(|r| r.pack) {
                if self.is_dub_pack_release(season, release)? {
                    packs.insert(release.id);
                }
            }
        }
        let there = self.present(item_id)?;
        let there_is_av1 = there.as_ref().is_some_and(crate::codec::Present::is_av1);
        let fits = |r: &Release| {
            let Some(rank) = place(r.quality.as_deref()) else { return false };
            r.rejected_reason.is_none()
                && r.grabbed_at.is_none()
                && (!r.pack || packs.contains(&r.id))
                && !r.other_episode
                && match wish {
                    Wish::Dub => says_both(&r.title),
                    Wish::Reported => {
                        place(current.as_deref()).is_none_or(|now| rank <= now)
                            && !only_dubbed(&r.title)
                            && (!has_dub || says_both(&r.title))
                    }
                    Wish::Codec => {
                        says_both(&r.title)
                            && matches!(Codec::said(&r.title), Some(Codec::H264 | Codec::H265))
                            && place(current.as_deref()).is_none_or(|now| rank <= now)
                            && liking(&r.title) >= now_liked
                    }
                    _ => {
                        place(current.as_deref()).is_some_and(|now| rank <= now)
                            && liking(&r.title) >= now_liked
                            && !only_dubbed(&r.title)
                            // What is preferred is no reason to put AV1 in the place of another codec.
                            && (there_is_av1 || wants_av1 || Codec::said(&r.title) != Some(Codec::Av1))
                            && has_the_words(&preferred, &required, &r.title)
                            && (!has_dub || says_both(&r.title))
                    }
                }
        };
        let mut fitting = releases.into_iter().filter(fits);
        let Some(release) = fitting.next() else { return Ok(None) };
        let codec = Codec::said(&release.title);
        let left = fitting.filter(|r| Codec::said(&r.title) == Some(Codec::Av1)).count();
        let why = match (wish, codec) {
            (Wish::Dub, _) if wants_av1 => None,
            (Wish::Dub, Some(Codec::Av1)) => {
                Some("It is AV1: no other release of 720 lines or more that may be taken has the dub.".to_string())
            }
            (Wish::Dub, _) if left > 0 => Some(format!(
                "{} {left} in AV1 with the dub {} left, as most Apple TVs cannot play that.",
                codec.map_or_else(|| "It does not say that it is AV1;".into(), |c| format!("It is {};", c.name())),
                if left == 1 { "was" } else { "were" }
            )),
            (Wish::Codec, Some(codec)) => Some(format!(
                "It has the dub in {}; the file here is AV1, which most Apple TVs cannot play.",
                codec.name()
            )),
            _ => None,
        };
        let why = why.or_else(|| release.behind.as_deref().map(taken_although));
        let mut message = match wish {
            Wish::Dub => format!("Grabbed {} for its dub", release.title),
            Wish::Codec => format!("Grabbed {} in place of a file in AV1", release.title),
            Wish::Reported => format!("Grabbed {} in place of a file that somebody reported", release.title),
            _ => format!("Grabbed {} because it has what is preferred", release.title),
        };
        if let Some(why) = &why {
            message = format!("{message}. {why}");
        }
        let season = season.filter(|_| release.pack);
        Ok(Some(Better { release, wish, message, why, season }))
    }

    /// What a title and its library prefer, and what they require.
    pub(super) fn words_of(&self, title_id: i64) -> IndexerResult<(Vec<String>, Vec<String>)> {
        let title = self.catalog.title(title_id)?;
        let library = title.library_id.map(|id| self.catalog.library(id)).transpose()?;
        let of_library = library.map(|l| (l.release_preferences(), l.release_required())).unwrap_or_default();
        Ok((
            title.preferences.into_iter().chain(of_library.0).collect(),
            title.required.into_iter().chain(of_library.1).collect(),
        ))
    }

    /// The languages that count as the dub of a title.
    pub fn dubs_of(&self, title_id: i64) -> IndexerResult<Dubs> {
        let sql = "SELECT original_language FROM title WHERE id = ?1";
        let original: Option<String> = self.db.read()?.query_row(sql, [title_id], |r| r.get(0))?;
        Ok(Dubs::of(&self.catalog.settings().get_text("releases.languages"), original.as_deref()))
    }

    /// Whether a title or its library prefers or requires the dub.
    pub fn wants_dub(&self, title_id: i64) -> IndexerResult<bool> {
        let (preferred, required) = self.words_of(title_id)?;
        Ok(preferred.iter().chain(&required).any(|entry| ar_catalog::asks_for_dub(entry)))
    }

    /// Items whose file came from a release that has nothing of what is preferred, or lacks a required word. Only
    /// where files are kept, the quality profile allows upgrades, and the name of the release is known.
    pub fn words_candidates(&self) -> IndexerResult<Vec<i64>> {
        let jit_on = self.lifecycle_settings_jit()?;
        let rows: Vec<(i64, i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT i.id, i.title_id, f.release_name
                   FROM item i JOIN title t ON t.id = i.title_id JOIN library l ON l.id = t.library_id
                   JOIN quality_profile p ON p.id = coalesce(t.quality_profile_id, l.quality_profile_id)
                   JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
                  WHERE i.state = 'on_disk' AND i.kind IN ('movie', 'episode') AND p.upgrades_allowed = 1
                    AND f.release_name IS NOT NULL AND f.quality IS NOT NULL
                    AND (coalesce(t.retention, l.retention, 'keep') != 'jit' OR NOT ?1)
                    AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
                  ORDER BY i.id",
            )?;
            stmt.query_map([jit_on], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let mut words = std::collections::HashMap::new();
        let mut lacking = Vec::new();
        for (item_id, title_id, name) in rows {
            if let std::collections::hash_map::Entry::Vacant(place) = words.entry(title_id) {
                place.insert(self.words_of(title_id)?);
            }
            let (preferred, required) = &words[&title_id];
            if !has_the_words(preferred, required, &name) {
                lacking.push(item_id);
            }
        }
        Ok(lacking)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_name_that_says_both_sounds_is_taken_for_a_dub() {
        let says_both = |name: &str| Dubs::of("en", Some("ja")).says_both(name);
        for name in [
            "Made.Up.Show.S01E02.1080p.WEB-DL.Dual-Audio.H.264-ONE",
            "Made.Up.Show.S01E02.DUAL.1080p.WEB.H264-ONE",
            "[Group] Made Up Show - 02 [1080p][Multi-Audio]",
            "[Group] Made Up Show - 02 (Dual Audio) [1080p]",
        ] {
            assert!(says_both(name), "{name}");
        }
        for name in [
            "[Group] Made Up Show - 02 [1080p][Multi-Subs]",
            "[Group] Made Up Show - 02 (English Dub) [1080p]",
            "Made.Up.Show.S01E02.DUBBED.1080p.WEB.H264-ONE",
            "Made.Up.Show.S01E02.1080p.WEB-DL.H.264-ONE",
        ] {
            assert!(!says_both(name), "{name}");
        }
        assert!(only_dubbed("Made.Up.Show.S01E02.DUBBED.1080p.WEB.H264-ONE"));
        assert!(only_dubbed("[Group] Made Up Show - 02 (English Dub) [1080p]"));
        for name in [
            "Made.Up.Show.S01E02.Dual-Audio.Dubbed.1080p.WEB.H264-ONE",
            "Made.Up.Show.S01E02.1080p.WEB.H264-ONE",
            "Made.Up.Show.S01E02.GERMAN.DUBBED.DL.1080p.WEB.H264-ONE",
        ] {
            assert!(!only_dubbed(name), "{name}");
        }
    }

    #[test]
    fn one_preferred_word_is_enough_and_every_required_one_must_be_there() {
        let list = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let (liked, none) = (list(&["ONE", "TWO"]), list(&[]));
        assert!(has_the_words(&liked, &none, "Show.S01E01.1080p-TWO"));
        assert!(!has_the_words(&liked, &none, "Show.S01E01.1080p-THREE"));
        assert!(has_the_words(&none, &none, "Show.S01E01.1080p-THREE"));
        assert!(!has_the_words(&none, &list(&["HEVC"]), "Show.S01E01.1080p-ONE"));
        // The dub is told by the sound tracks of the file.
        assert!(has_the_words(&list(&["Dual Audio"]), &list(&["Dubbed | Dual"]), "Show.S01E01.1080p-ONE"));
    }
}
