//! A season pack for the dub: taken before single episodes where enough of a season lacks it (docs/nightly-search.md).

use std::collections::HashSet;
use std::sync::Arc;

use ar_parser::language::Dubs;

use super::*;
use crate::codec::Codec;
use crate::night::{DOWNLOADS_WITHIN_SECS, MOST_DOWNLOADS};

/// Which episodes on disk of a title lack the dub that is wanted. Their sound tracks say it, which the file rules read.
pub type LacksDub = Arc<dyn Fn(i64) -> Vec<i64> + Send + Sync>;

/// The season of an episode, where a pack for the dub may be taken.
pub(super) struct DubSeason {
    /// The episodes on disk that lack the dub and may get another file now.
    pub lacking: Vec<i64>,
    library_id: i64,
    dubs: Dubs,
    /// The packs that were taken for it before, by their names.
    tried: HashSet<String>,
}

impl Indexers {
    /// Ask this which files lack a dub. Without it no season pack is taken for one.
    pub fn ask_what_lacks_a_dub(&self, lacks: LacksDub) {
        let _ = self.lacks_dub.set(lacks);
    }

    /// The same indexers, which know of no file that lacks a dub.
    pub fn without_dub_packs(&self) -> Self {
        Self { lacks_dub: Arc::default(), ..self.clone() }
    }

    /// The season of an episode, when a pack for the dub may be taken: it has wholly aired, and its episodes without a dub
    /// and without a file are together at least three or half of it.
    pub(super) fn dub_season(&self, item_id: i64) -> IndexerResult<Option<DubSeason>> {
        let Some(lacks) = self.lacks_dub.get() else { return Ok(None) };
        let Some(info) = self.season_info(item_id)?.filter(|info| info.fully_aired) else { return Ok(None) };
        if self.packs_did_not_hold(item_id)? {
            return Ok(None);
        }
        let lacking = self.lacking_in(&info, lacks)?;
        if lacking.is_empty() {
            return Ok(None);
        }
        let episodes = json!(info.episodes).to_string();
        let conn = self.db.read()?;
        let (missing, library_id): (i64, Option<i64>) = conn.query_row(
            "SELECT (SELECT count(*) FROM item WHERE id IN (SELECT value FROM json_each(?1)) AND state IN ('wanted', 'unavailable')
                       AND id NOT IN (SELECT item_id FROM hands_off)),
                    (SELECT library_id FROM title WHERE id = ?2)",
            params![episodes, info.title_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let Some(library_id) = library_id else { return Ok(None) };
        let gain = lacking.len() as i64 + missing;
        if gain < 3 && gain * 2 < info.episodes.len() as i64 {
            return Ok(None);
        }
        let mut stmt = conn.prepare(
            "SELECT DISTINCT d.id, d.name, d.created_at FROM download d JOIN pack_item p ON p.download_id = d.id
              WHERE p.item_id IN (SELECT value FROM json_each(?1))",
        )?;
        let before: Vec<(String, i64)> =
            stmt.query_map([&episodes], |r| Ok((r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        let lately = before.iter().filter(|(_, at)| *at > now() - DOWNLOADS_WITHIN_SECS).count() as i64;
        if lately >= MOST_DOWNLOADS {
            return Ok(None);
        }
        let tried = before.iter().map(|(name, _)| name_key(name)).collect();
        Ok(Some(DubSeason { lacking, library_id, dubs: self.dubs_of(info.title_id)?, tried }))
    }

    /// The episodes of a season that lack the dub and may get another file now.
    fn lacking_in(&self, info: &SeasonInfo, lacks: &LacksDub) -> IndexerResult<Vec<i64>> {
        let mut lacking = Vec::new();
        for id in lacks(info.title_id).into_iter().filter(|id| info.episodes.contains(id)) {
            if self.may_better(id)?.is_none() {
                lacking.push(id);
            }
        }
        Ok(lacking)
    }

    /// The other episodes of its season that lack the dub, whether or not a pack may be taken.
    pub(super) fn others_without_dub(&self, item_id: i64) -> IndexerResult<Vec<i64>> {
        let (Some(lacks), Some(info)) = (self.lacks_dub.get(), self.season_info(item_id)?) else {
            return Ok(Vec::new());
        };
        Ok(self.lacking_in(&info, lacks)?.into_iter().filter(|id| *id != item_id).collect())
    }

    /// Whether a pack of the whole season, as it was judged to be, may be taken for its dub.
    pub(super) fn is_dub_pack(
        &self,
        season: &DubSeason,
        name: &str,
        bytes: i64,
        protocol: &str,
    ) -> IndexerResult<bool> {
        // One of several seasons would bring much that nobody waits for.
        let one_season =
            decision::pack_seasons(name).is_none_or(|(seasons, _)| matches!(seasons, decision::PackSeasons::One(_)));
        Ok(one_season
            && season.dubs.says_both(name)
            && !season.tried.contains(&name_key(name))
            && !self.av1_pack_waits(season, name)?
            && self.lifecycle.fits_beside_kept_files(season.library_id, bytes, protocol == "usenet")?)
    }

    /// Whether a pack is in AV1, and one of the episodes it is for has a release of its own in another codec that goes before
    /// AV1: then that one goes first.
    fn av1_pack_waits(&self, season: &DubSeason, name: &str) -> IndexerResult<bool> {
        if Codec::said(name) != Some(Codec::Av1) {
            return Ok(false);
        }
        for id in &season.lacking {
            let beside = self.beside(*id)?;
            let of_its_own = |r: &Release| {
                !r.pack
                    && !r.other_episode
                    && r.rejected_reason.is_none()
                    && r.grabbed_at.is_none()
                    && season.dubs.says_both(&r.title)
                    && Codec::said(&r.title) != Some(Codec::Av1)
                    && !beside.is_low(r.quality.as_deref())
            };
            if !beside.av1_is_asked_for && self.releases(*id)?.iter().any(of_its_own) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The same for a stored release.
    pub(super) fn is_dub_pack_release(&self, season: &DubSeason, release: &Release) -> IndexerResult<bool> {
        Ok(release.pack
            && release.preferred.iter().any(|p| p == preferences::WHOLE_SEASON)
            && self.is_dub_pack(season, &release.title, release.size_bytes, &release.protocol)?)
    }

    /// Take a season pack for its dub. It is a download to better the files of every episode that lacks it, and the
    /// missing episodes wait for it. `found_for` is the episode whose search found it, which may be a missing one.
    pub(super) fn take_dub_pack(
        &self,
        found_for: i64,
        release_id: i64,
        name: &str,
        season: &DubSeason,
        why: Option<String>,
    ) -> IndexerResult<SearchOutcome> {
        let own = if season.lacking.contains(&found_for) { found_for } else { season.lacking[0] };
        let download_id = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute("UPDATE release SET grabbed_at = ?1 WHERE id = ?2", params![now(), release_id])?;
            // It is the same release for each of them, and is taken once.
            for id in season.lacking.iter().filter(|id| **id != found_for) {
                tx.execute(
                    "INSERT INTO release (item_id, indexer_id, protocol, title, guid, download_url, size_bytes, published_at, quality,
                                          release_group, score, rejected_reason, grabbed_at, found_at, format_score, formats, seeders,
                                          preferred, torrent, info_url, freeleech)
                     SELECT ?1, indexer_id, protocol, title, guid, download_url, size_bytes, published_at, quality,
                            release_group, score, NULL, ?2, found_at, format_score, formats, seeders,
                            preferred, torrent, info_url, freeleech
                       FROM release WHERE id = ?3
                     ON CONFLICT (item_id, guid) DO UPDATE SET grabbed_at = excluded.grabbed_at",
                    params![id, now(), release_id],
                )?;
            }
            tx.execute(
                "INSERT INTO download (item_id, release_id, protocol, name, state, total_bytes, created_at, is_upgrade, wish)
                 SELECT ?1, o.id, o.protocol, o.title, 'queued', o.size_bytes, ?2, 1, 'dub'
                   FROM release r JOIN release o ON o.guid = r.guid AND o.item_id = ?1 WHERE r.id = ?3",
                params![own, now(), release_id],
            )?;
            let id = tx.last_insert_rowid();
            for item in &season.lacking {
                tx.execute("INSERT INTO pack_item (download_id, item_id) VALUES (?1, ?2)", params![id, item])?;
            }
            tx.commit()?;
            id
        };
        let tied = self.tie_pack(download_id, own, name)?;
        let title_id: i64 =
            self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [own], |r| r.get(0))?;
        let along = if tied > 0 { format!(", and for {tied} missing") } else { String::new() };
        let mut message = format!("Grabbed {name} for the dub of {} episodes{along}", season.lacking.len());
        if let Some(why) = &why {
            message = format!("{message}. {why}");
        }
        self.lifecycle.record("grabbed", Some(title_id), Some(own), None, &message)?;
        self.queue_download(download_id, if tied > 0 { 10 } else { 0 })?;
        Ok(SearchOutcome::Grabbed { download_id, release_title: name.to_string(), why })
    }
}
