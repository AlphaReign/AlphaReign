//! A title as the plan needs it: its episodes, what AlphaReign has of each, and who looks after it.

use std::collections::HashMap;

use ar_catalog::{Catalog, CatalogError, CatalogResult, Found, TitleDetail};
use ar_db::Db;
use ar_sources::{Ids, find_title};
use serde::{Deserialize, Serialize};

/// A title of the plan: one that is here, or one to be added from TMDB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TitleRef {
    pub series: bool,
    pub found: Found,
}

/// Season and number, as TMDB counts them. `None` for a film.
pub type Episode = Option<(i64, i64)>;

/// A film, or an episode of a series.
#[derive(Debug, Clone, Default)]
pub struct Slot {
    pub episode: Episode,
    /// How releases and Sonarr count it, where that differs.
    pub other: Episode,
    pub item: Option<i64>,
    pub state: String,
    /// The files AlphaReign has of it: library and path in it.
    pub files: Vec<(i64, String)>,
    pub hands_off: bool,
    /// The file of this plan that it gets.
    pub gets: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Shape {
    pub label: String,
    pub library_id: Option<i64>,
    pub slots: Vec<Slot>,
    /// The title is left alone as a whole already.
    pub hands_off: bool,
    /// Here, and nobody asks for it: no file, no open request, nothing wanted or on its way. Nothing but its name is in
    /// its library, so it can go where its files are.
    pub free: bool,
}

impl Shape {
    /// Free, and not left alone yet.
    pub fn idle(&self) -> bool {
        self.free && !self.hands_off
    }
}

pub fn label(name: &str, year: Option<i64>) -> String {
    match year {
        Some(year) => format!("{name} ({year})"),
        None => name.to_string(),
    }
}

/// "S01E02", nothing for a film.
pub fn code(episode: Episode) -> String {
    episode.map(|(season, number)| format!("S{season:02}E{number:02}")).unwrap_or_default()
}

impl Shape {
    /// The slot of an episode as an app counts it. Sonarr counts as releases do, so there that comes first; a media
    /// server and a file name are read as TMDB counts, which comes first for them.
    pub fn slot(&self, episode: Episode, as_releases: bool) -> Option<usize> {
        if episode.is_none() {
            return self.slots.iter().position(|slot| slot.episode.is_none());
        }
        let own = || self.slots.iter().position(|slot| slot.episode == episode);
        let other = || self.slots.iter().position(|slot| slot.other == episode);
        // Where releases count otherwise, TMDB's own number of that episode would be another one.
        let unchanged = || self.slots.iter().position(|slot| slot.episode == episode && slot.other.is_none());
        if as_releases { other().or_else(unchanged) } else { own().or_else(other) }
    }

    /// The slot of an episode counted from the first one, specials left out.
    pub fn slot_from_first(&self, number: i64) -> Option<usize> {
        let mut in_order: Vec<(Episode, usize)> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.episode.is_some_and(|(season, _)| season > 0))
            .map(|(at, slot)| (slot.episode, at))
            .collect();
        in_order.sort_unstable();
        in_order.get(usize::try_from(number - 1).ok()?).map(|(_, at)| *at)
    }

    pub fn of(db: &Db, title: &TitleDetail) -> CatalogResult<Self> {
        let conn = db.read()?;
        let (hands_off, asked): (bool, bool) = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM hands_off_title WHERE title_id = ?1),
                    EXISTS (SELECT 1 FROM request WHERE title_id = ?1 AND state IN ('active', 'pending'))",
            [title.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let single: Vec<i64> = {
            let mut stmt = conn.prepare(
                "SELECT h.item_id FROM hands_off_item h JOIN item i ON i.id = h.item_id WHERE i.title_id = ?1",
            )?;
            stmt.query_map([title.id], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        let places: HashMap<i64, i64> = {
            let mut stmt = conn.prepare(
                "SELECT f.id, f.library_id FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE i.title_id = ?1 AND f.deleted_at IS NULL",
            )?;
            stmt.query_map([title.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        let slots: Vec<Slot> = title
            .items
            .iter()
            .filter(|item| matches!(item.kind.as_str(), "movie" | "episode"))
            .map(|item| Slot {
                episode: item.season_number.zip(item.episode_number),
                other: item.alt_season.zip(item.alt_episode),
                item: Some(item.id),
                state: item.state.clone(),
                files: title
                    .files
                    .iter()
                    .filter(|file| file.item_id == item.id)
                    .filter_map(|file| Some((*places.get(&file.id)?, file.path.clone())))
                    .collect(),
                hands_off: hands_off || single.contains(&item.id),
                gets: None,
            })
            .collect();
        let free = !asked
            && slots.iter().all(|slot| {
                slot.files.is_empty() && matches!(slot.state.as_str(), "not_on_disk" | "deleted" | "unavailable")
            });
        Ok(Self { label: label(&title.name, title.year), library_id: title.library_id, slots, hands_off, free })
    }
}

/// The titles of one plan, each asked for once.
pub struct Titles<'a> {
    db: &'a Db,
    catalog: &'a Catalog,
    known: HashMap<TitleRef, Result<Shape, String>>,
    ids: HashMap<(bool, &'static str, String), Option<TitleRef>>,
}

impl<'a> Titles<'a> {
    pub fn new(db: &'a Db, catalog: &'a Catalog) -> Self {
        Self { db, catalog, known: HashMap::new(), ids: HashMap::new() }
    }

    /// Which title a set of ids is. `None` when TMDB does not know them either.
    pub async fn resolve(&mut self, ids: &Ids) -> CatalogResult<Option<TitleRef>> {
        let keys: Vec<_> = ids.known().into_iter().map(|(source, value)| (ids.series, source, value)).collect();
        if let Some(found) = keys.iter().find_map(|key| self.ids.get(key).copied().flatten()) {
            self.remember(&keys, Some(found));
            return Ok(Some(found));
        }
        if !keys.is_empty() && keys.iter().all(|key| self.ids.contains_key(key)) {
            return Ok(None);
        }
        let found = find_title(self.catalog, ids).await?.map(|found| TitleRef { series: ids.series, found });
        self.remember(&keys, found);
        Ok(found)
    }

    fn remember(&mut self, keys: &[(bool, &'static str, String)], title: Option<TitleRef>) {
        for key in keys {
            let kept = self.ids.entry(key.clone()).or_default();
            *kept = kept.or(title);
        }
    }

    /// Which title a set of ids is among those of the plan and the catalogue. TMDB is not asked.
    pub fn look_up(&self, ids: &Ids) -> CatalogResult<Option<TitleRef>> {
        for (source, value) in ids.known() {
            if let Some(found) = self.ids.get(&(ids.series, source, value.clone())).copied().flatten() {
                return Ok(Some(found));
            }
            if let Some(id) = self.catalog.title_id_for(source, &value)?
                && (self.catalog.title(id)?.kind == "series") == ids.series
            {
                return Ok(Some(TitleRef { series: ids.series, found: Found::Here(id) }));
            }
        }
        Ok(None)
    }

    /// The same title when it is in the catalogue already under that TMDB id.
    pub fn here_if_known(&self, title: TitleRef) -> CatalogResult<TitleRef> {
        let Found::AtTmdb(tmdb) = title.found else { return Ok(title) };
        let source = if title.series { "tmdb_tv" } else { "tmdb_movie" };
        Ok(match self.catalog.title_id_for(source, &tmdb.to_string())? {
            Some(id) => TitleRef { found: Found::Here(id), ..title },
            None => title,
        })
    }

    /// Read a title, from the catalogue or from TMDB. The inner error says why it cannot be taken.
    pub async fn load(&mut self, title: TitleRef) -> CatalogResult<Result<(), String>> {
        if let Some(known) = self.known.get(&title) {
            return Ok(known.as_ref().map(|_| ()).map_err(Clone::clone));
        }
        let shape = match title.found {
            Found::Here(id) => Ok(Shape::of(self.db, &self.catalog.title(id)?)?),
            Found::AtTmdb(tmdb) => match self.at_tmdb(title.series, tmdb).await {
                Ok(shape) => Ok(shape),
                Err(CatalogError::NotFound(_)) => Err("TMDB does not know this title".to_string()),
                Err(error) => return Err(error),
            },
        };
        let answer = shape.as_ref().map(|_| ()).map_err(Clone::clone);
        self.known.insert(title, shape);
        Ok(answer)
    }

    async fn at_tmdb(&self, series: bool, tmdb: i64) -> CatalogResult<Shape> {
        if !series {
            let movie = self.catalog.tmdb().movie(tmdb).await?;
            return Ok(Shape {
                label: label(&movie.title, movie.year()),
                slots: vec![Slot { state: "not_on_disk".into(), ..Default::default() }],
                ..Default::default()
            });
        }
        let (show, episodes) = self.catalog.tmdb().show(tmdb).await?;
        let seasons = show.seasons.iter().filter(|season| season.season_number > 0).count();
        // Not read for now is no answer: without it a file would go to another episode than the one it is.
        let other: HashMap<(i64, i64), (i64, i64)> = match self.catalog.tmdb().alternate_numbers(tmdb, seasons).await {
            Ok(numbers) => numbers.into_iter().collect(),
            Err(CatalogError::NotFound(_)) => HashMap::new(),
            Err(error) => return Err(error),
        };
        let slots = episodes
            .iter()
            .map(|episode| {
                let own = (episode.season_number, episode.episode_number);
                Slot {
                    episode: Some(own),
                    other: other.get(&own).copied().filter(|other| *other != own),
                    state: "not_on_disk".into(),
                    ..Default::default()
                }
            })
            .collect();
        Ok(Shape { label: label(&show.name, show.year()), slots, ..Default::default() })
    }

    pub fn keep(&mut self, title: TitleRef, shape: Shape) {
        self.known.insert(title, Ok(shape));
    }

    pub fn get(&self, title: &TitleRef) -> Option<&Shape> {
        self.known.get(title).and_then(|shape| shape.as_ref().ok())
    }

    pub fn get_mut(&mut self, title: &TitleRef) -> Option<&mut Shape> {
        self.known.get_mut(title).and_then(|shape| shape.as_mut().ok())
    }
}
