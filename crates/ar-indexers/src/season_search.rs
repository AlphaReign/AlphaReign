//! One search for a season that serves each of its episodes which lacks the dub (docs/nightly-search.md).

use super::*;

/// Whether the answer of an indexer for a season holds all that a search for one of its episodes would bring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Whole {
    No,
    /// For those episodes it brought something for. A search for another one would also ask by name.
    WhereFound,
    Yes,
}

impl Whole {
    /// Whether an episode, with the releases that were judged for it, needs no search of its own.
    pub fn for_one(self, judged: &[JudgedRelease]) -> bool {
        let its = |j: &JudgedRelease| {
            !is_pack(&j.release.title) && !j.rejected.as_deref().is_some_and(decision::is_another_episode)
        };
        match self {
            Whole::No => false,
            Whole::WhereFound => judged.iter().any(its),
            Whole::Yes => true,
        }
    }
}

/// An episode, for judging releases for it.
pub(super) struct EpisodeRow {
    pub season: i64,
    pub episode: i64,
    pub runtime_minutes: Option<i64>,
    pub absolute: Option<i64>,
    pub alt: Option<(i64, i64)>,
    pub air_date: Option<String>,
}

/// One page of nyaa's feed.
const NYAA_PAGE: usize = 75;
/// The pages of other sites are of any length; none is known to be shorter than this.
const SITE_PAGE: usize = 20;

/// Add the releases that are not there yet.
pub(super) fn add(found: &mut Vec<newznab::FoundRelease>, more: Vec<newznab::FoundRelease>) {
    for release in more {
        if !found.iter().any(|known| known.guid == release.guid) {
            found.push(release);
        }
    }
}

impl Indexers {
    pub(super) fn episode_row(&self, item_id: i64) -> IndexerResult<Option<EpisodeRow>> {
        let sql =
            "SELECT season_number, episode_number, runtime_minutes, absolute_number, alt_season, alt_episode, air_date
                     FROM item WHERE id = ?1 AND season_number IS NOT NULL AND episode_number IS NOT NULL";
        Ok(self
            .db
            .read()?
            .query_row(sql, [item_id], |r| {
                Ok(EpisodeRow {
                    season: r.get(0)?,
                    episode: r.get(1)?,
                    runtime_minutes: r.get(2)?,
                    absolute: r.get(3)?,
                    alt: r.get::<_, Option<i64>>(4)?.zip(r.get::<_, Option<i64>>(5)?),
                    air_date: r.get(6)?,
                })
            })
            .optional()?)
    }

    /// Whether the season of an episode was searched for at an indexer tonight, and whether the answer was whole for it.
    pub(super) fn served_tonight(&self, item_id: i64, indexer_id: i64) -> IndexerResult<Option<bool>> {
        let Some(since) = self.night_since else { return Ok(None) };
        let sql = "SELECT whole FROM season_served WHERE item_id = ?1 AND indexer_id = ?2 AND at >= ?3";
        Ok(self.db.read()?.query_row(sql, params![item_id, indexer_id, since], |r| r.get(0)).optional()?)
    }

    pub(super) fn note_served(&self, item_id: i64, indexer_id: i64, whole: bool) -> IndexerResult<()> {
        self.db.write().execute(
            "INSERT INTO season_served (item_id, indexer_id, at, whole) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (item_id, indexer_id) DO UPDATE SET at = excluded.at, whole = excluded.whole",
            params![item_id, indexer_id, now(), whole],
        )?;
        Ok(())
    }

    /// Whether the search for its season brought what there is for an episode, so that it can be looked at without a call.
    pub fn needs_no_call(&self, item_id: i64) -> IndexerResult<bool> {
        for indexer in self.list()? {
            if self.served_tonight(item_id, indexer.id)? == Some(true) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Ask a site with a definition once.
    pub(super) async fn ask_site(
        &self,
        indexer: &Indexer,
        definition: &ar_cardigann::Definition,
        query: &ar_cardigann::Query,
    ) -> IndexerResult<Vec<newznab::FoundRelease>> {
        if !meter::may_ask()? {
            return Ok(Vec::new());
        }
        let releases = ar_cardigann::search(definition, &indexer.config, Some(&indexer.url), query)
            .await
            .map_err(definition_error)?;
        let as_found = |release: ar_cardigann::Found| newznab::FoundRelease {
            title: release.title,
            guid: release.guid,
            download_url: release.download,
            size_bytes: release.size_bytes,
            published_at: release.published_at,
            seeders: release.seeders,
            passworded: false,
            info_url: None,
            freeleech: release.freeleech,
        };
        Ok(releases.into_iter().map(as_found).collect())
    }

    /// Ask one indexer for all it has of a season, for `episodes` of it at once: its packs, and the releases of
    /// each episode where a question for them all can be asked. `one` is any of them.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn search_each_of_season(
        &self,
        indexer: &Indexer,
        one: &decision::WantedEpisode<'_>,
        names: &[&str],
        title: &ar_catalog::TitleDetail,
        season: i64,
        anime: bool,
        episodes: usize,
    ) -> IndexerResult<(Vec<newznab::FoundRelease>, Whole)> {
        let mut found = Vec::new();
        // The name alone finds everything that the name with any more words does.
        let by_name = words_to_search(names, 3);
        let mut whole = !by_name.is_empty();
        match indexer.kind.as_str() {
            "newznab" | "torznab" => {
                return self.search_each_by_number(indexer, one, names, title, season, episodes).await;
            }
            "nyaa" => {
                let section = if anime { nyaa::Section::Anime } else { nyaa::Section::LiveAction };
                for name in by_name {
                    let page = nyaa::search(&self.http, &indexer.url, &[name.to_string()], section).await?;
                    whole = page.len() < NYAA_PAGE;
                    add(&mut found, page);
                    if !whole {
                        break;
                    }
                }
            }
            _ => {
                let definition = self.definition_of(indexer)?;
                for (index, name) in by_name.into_iter().enumerate() {
                    if index > 0 {
                        let pause = definition.request_delay.clamp(1.0, 10.0);
                        tokio::time::sleep(std::time::Duration::from_secs_f64(pause)).await;
                    }
                    let query =
                        ar_cardigann::Query { keywords: name.to_string(), kind: "tv".into(), ..Default::default() };
                    let page = self.ask_site(indexer, &definition, &query).await?;
                    whole = page.len() < SITE_PAGE;
                    add(&mut found, page);
                    if !whole {
                        break;
                    }
                }
            }
        }
        if whole && !meter::was_cut() {
            return Ok((found, Whole::Yes));
        }
        // Its packs have to be asked for by themselves then.
        add(&mut found, self.search_season_on(indexer, names, title, season, anime).await?);
        Ok((found, Whole::No))
    }

    /// The same at an indexer that knows a season by its number.
    async fn search_each_by_number(
        &self,
        indexer: &Indexer,
        one: &decision::WantedEpisode<'_>,
        names: &[&str],
        title: &ar_catalog::TitleDetail,
        season: i64,
        episodes: usize,
    ) -> IndexerResult<(Vec<newznab::FoundRelease>, Whole)> {
        // It is not to cost more than the searches it stands for.
        let mut left = (2 * episodes as i64).clamp(4, 30);
        let (http, base, key) = (&self.http, indexer.url.as_str(), indexer.api_key.as_str());
        let tells_total = indexer.kind == "newznab";
        let number = season.to_string();
        let mut found = Vec::new();
        let mut whole = Whole::No;
        if let Some(tvdb) = title.external_ids.get("tvdb").filter(|id| !id.is_empty()) {
            let query = [("t", "tvsearch"), ("tvdbid", tvdb.as_str()), ("season", &number), ("cat", TV_CATEGORIES)];
            match newznab::all_of(http, base, key, &query, tells_total, &mut left).await {
                Ok((list, all)) => {
                    found = list;
                    if all && !found.is_empty() {
                        whole = Whole::WhereFound;
                    }
                }
                Err(IndexerError::Refused(reason)) if reason.to_lowercase().contains("function") => {}
                Err(other) => return Err(other),
            }
        }
        if found.is_empty() {
            let query = [("t", "search"), ("q", title.name.as_str()), ("cat", TV_CATEGORIES)];
            let (list, all) = newznab::all_of(http, base, key, &query, tells_total, &mut left).await?;
            found = list;
            if all {
                whole = Whole::Yes;
            }
        }
        if whole != Whole::Yes {
            left -= 1;
            let pack = format!("{} S{season:02}", title.name);
            add(&mut found, newznab::search_by_name(http, base, key, TV_CATEGORIES, &pack).await?);
        }
        // Anime is posted as "Title - 30": each name alone finds every number.
        if whole != Whole::No && one.absolute.is_some() {
            for name in words_to_search(names, 4) {
                let query = [("t", "search"), ("q", name), ("cat", ANIME_CATEGORIES)];
                let (list, all) = newznab::all_of(http, base, key, &query, tells_total, &mut left).await?;
                add(&mut found, list);
                whole = if all { Whole::Yes } else { Whole::No };
                if !all {
                    break;
                }
            }
        }
        // A show with an episode on most days is posted by its day, which the season does not find.
        if (one.episode > 60 || one.season > 1900) && one.absolute.is_none() || meter::was_cut() {
            whole = Whole::No;
        }
        Ok((found, whole))
    }
}
