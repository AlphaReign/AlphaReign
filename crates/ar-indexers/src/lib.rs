//! Indexers and the search step: ask every indexer, judge each release, grab the best.

pub mod codec;
pub mod decision;
pub mod dub_pack;
pub mod formats;
mod meter;
pub mod newznab;
pub mod night;
pub mod nyaa;
pub mod preferences;
mod rest;
pub mod said;
mod season_search;

use ar_catalog::{Catalog, CatalogError};
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, hands_off, now};
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, JOB_SEARCH_ITEM, Lifecycle, LifecycleError, name_key};
use ar_parser::language::{Dubs, says_two_sounds};
use night::Wish;
use serde::Serialize;
use serde_json::json;

/// Job that fetches a grabbed release. Handled by the download engines.
pub const JOB_DOWNLOAD: &str = "download";
/// Job that runs one torrent download. Torrents have their own job kind and limit, so a long
/// line of Usenet downloads never keeps a torrent from starting, nor the other way round.
pub const JOB_TORRENT: &str = "torrent_download";
/// Job that looks at the newest releases of every indexer for all wanted items.
pub const JOB_POLL_FEEDS: &str = "poll_feeds";
/// Newznab movie categories: the whole 2000 range.
/// What a torrent release loses against a Usenet release of the same quality.
const TORRENT_PENALTY: i64 = 200;
/// What a freeleech torrent gains on another torrent of the same quality: less than a proper does.
const FREELEECH_BONUS: i64 = 30;
const MOVIE_CATEGORIES: &str = "2000,2010,2020,2030,2040,2045,2050,2060,2070,2080";
/// Newznab TV categories: the whole 5000 range.
const MUSIC_CATEGORIES: &str = "3000,3010,3020,3030,3040";
const ANIME_CATEGORIES: &str = "5070";
const TV_CATEGORIES: &str = "5000,5010,5020,5030,5040,5045,5050,5060,5070,5080";
/// Waits before a failing indexer is asked again, and before an unavailable item is searched again.
const INDEXER_BACKOFF: &[i64] = &[60, 300, 900, 1800, 3600, 3 * 3600, 6 * 3600, 12 * 3600, 24 * 3600];
const SEARCH_BACKOFF: &[i64] = &[900, 3600, 6 * 3600, 24 * 3600];

#[derive(Debug, thiserror::Error)]
pub enum IndexerError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("the indexer could not be reached: {0}")]
    Unreachable(String),
    #[error("{0}")]
    Refused(String),
    /// It was asked too often, or gave as many files as it gives.
    #[error("{0}")]
    LimitReached(String),
    #[error("the indexer sent an answer AlphaReign cannot read: {0}")]
    BadAnswer(String),
}

pub type IndexerResult<T> = Result<T, IndexerError>;

/// An error of a definition site, as an indexer error.
fn definition_error(error: ar_cardigann::CardigannError) -> IndexerError {
    use ar_cardigann::CardigannError as E;
    match error {
        E::Refused(reason) => IndexerError::Refused(reason),
        E::LimitReached(reason) => meter::limit_reached(reason),
        E::Unreachable(reason) => IndexerError::Unreachable(reason),
        E::Unsupported(reason) => IndexerError::Invalid(format!("AlphaReign cannot use this site yet: {reason}.")),
        E::BadDefinition(reason) => IndexerError::Invalid(format!("The definition cannot be read: {reason}.")),
    }
}

pub use formats::{Condition, CustomFormat};

/// By day, when no search at night does it, a few files at a time are looked for in better quality, and a few of
/// another release group than their season.
pub const UPGRADES_A_RUN: i64 = 10;
pub const GROUPS_A_RUN: usize = 5;
pub const UPGRADES_EVERY_SECS: i64 = 6 * 3600;

/// The limits an admin sets on one indexer.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexerOptions {
    pub daily_limit: Option<i64>,
    pub min_seeders: Option<i64>,
    pub seed_ratio_percent: Option<i64>,
    pub seed_hours: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Indexer {
    pub id: i64,
    pub name: String,
    pub kind: String,
    #[serde(serialize_with = "ar_db::address::serialize")]
    pub url: String,
    /// The key itself is never sent to a browser.
    pub has_api_key: bool,
    pub enabled: bool,
    pub priority: i64,
    pub failures: i64,
    pub disabled_until: Option<i64>,
    pub last_error: Option<String>,
    /// The most searches a day this indexer may be sent. `None` is no limit.
    pub daily_limit: Option<i64>,
    /// A torrent with fewer seeders than this is not taken.
    pub min_seeders: Option<i64>,
    /// How long torrents from here are seeded, when it differs from the setting for all torrents.
    pub seed_ratio_percent: Option<i64>,
    pub seed_hours: Option<i64>,
    /// Searches sent in the last 24 hours and the last 7 days, how many of the week's failed,
    /// and how long an answer took on average, in milliseconds.
    pub calls_today: i64,
    pub calls_week: i64,
    pub failed_week: i64,
    pub average_ms: i64,
    /// For a site that AlphaReign searches by a definition: the id of that definition.
    pub definition: Option<String>,
    /// What the admin filled in for the definition. It can hold a password or a cookie, so
    /// it is never sent to a browser.
    #[serde(skip)]
    pub config: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    api_key: String,
}

/// Whose fault a failed or stopped download is, which decides what the blocklist does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blame {
    /// The release itself is bad: an incomplete post, a broken archive, no video in it. It is
    /// not taken again, for this item or another.
    Release,
    /// It may be the moment's and not the release's: the file could not be fetched, a server did
    /// not answer. Kept off for [`RETRY_AFTER_SECS`]; the
    /// [`MOMENT_FAILURES_FOR_GOOD`]th such failure blocks it for good.
    Moment,
    /// A torrent for which no peer answered, or from which nothing arrived. As [`Blame::Moment`], but the same torrent is kept off at
    /// every indexer, and for [`rest::NO_PEERS_REST_SECS`].
    NoPeers,
    /// Not the release's at all: the item was no longer wanted, a person stopped it, the
    /// downloader could not start. Nothing goes on the blocklist.
    NotTheRelease,
}

/// How the reason starts when a release taken for an episode holds no file of it. The import says
/// the same; such a release is good for other episodes and is not blocked.
pub const NO_FILE_FOR_EPISODE: &str = "The release holds no file for";

/// How long a release that failed for a reason of the moment is kept off.
pub const RETRY_AFTER_SECS: i64 = 12 * 3600;
/// After this many failures of the moment a release is blocked for good.
pub const MOMENT_FAILURES_FOR_GOOD: i64 = 3;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub id: i64,
    pub item_id: i64,
    pub indexer_name: Option<String>,
    pub title: String,
    pub size_bytes: i64,
    pub published_at: Option<i64>,
    pub quality: Option<String>,
    pub release_group: Option<String>,
    pub score: i64,
    /// The sum of the scores of the custom formats it matched.
    pub format_score: i64,
    /// Names of the custom formats it matched.
    pub formats: Vec<String>,
    /// The library's preferences it matched, best first.
    pub preferred: Vec<String>,
    /// It holds more than one episode: a season pack, a batch or a double episode.
    pub pack: bool,
    pub rejected_reason: Option<String>,
    /// Why it stands behind others that may be taken too, in a sentence: its codec, or that it is much smaller than the
    /// file there. None for every other, and for one that may not be taken.
    pub behind: Option<String>,
    /// It is not this episode at all: it was found by a wider search, for another episode.
    pub other_episode: bool,
    pub grabbed_at: Option<i64>,
    /// `usenet` or `torrent`.
    pub protocol: String,
    /// How many peers have the whole torrent, when the indexer said.
    pub seeders: Option<i64>,
    /// The page of the release at the indexer.
    pub info_url: Option<String>,
    pub freeleech: bool,
    /// What its name says of the picture and the sound: `codec`, `languages` and `dub`.
    #[serde(flatten)]
    pub said: said::Said,
}

/// True for a setting of a site whose value is not shown again: a password, a cookie, a key.
fn is_secret_setting(definition: &ar_cardigann::Definition, name: &str) -> bool {
    let kind = definition.settings.iter().find(|s| s.name == name).map(|s| s.kind.as_str()).unwrap_or("");
    let lower = name.to_lowercase();
    kind == "password" || ["cookie", "key", "pass", "token", "secret", "pin"].iter().any(|part| lower.contains(part))
}

/// How a release a rule keeps off is rejected; the reason follows.
const BLOCKED_BY_RULE: &str = "It is on the blocklist: ";
/// A pack of the whole season would do, but the season is on disk but for an episode or two. Only the
/// file rules take such a pack, for the episodes they met.
const PACK_BRINGS_LITTLE: &str = "Most of its season is on disk: a season pack would bring little but this episode";
/// So many releases refused by the rules, and no better quality is searched for any more.
const REFUSED_BY_RULES: i64 = 3;

/// The lines of picture a quality stands for: 1080 of "WEBDL-1080p", 480 of "DVD".
pub fn lines_of(quality: &str) -> u32 {
    quality.rsplit('-').next().and_then(|q| q.strip_suffix('p')).and_then(|q| q.parse().ok()).unwrap_or(480)
}

/// True when a release name is of more than one episode: a season pack, a batch or a double episode.
fn is_pack(release_title: &str) -> bool {
    if decision::pack_seasons(release_title).is_some() {
        return true;
    }
    match ar_parser::parse_episode(release_title) {
        Some(parsed) => parsed.full_season || parsed.episodes.len() > 1,
        None => ar_parser::parse_anime(release_title).is_some_and(|parsed| parsed.episodes.len() > 1),
    }
}

/// A release on the blocklist.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Blocked {
    pub id: i64,
    pub release_title: String,
    pub reason: String,
    /// The reason without its details, to choose entries by: "the release is incomplete".
    pub reason_kind: String,
    pub at: i64,
    /// Until when it is kept off; `None` is for good.
    pub until: Option<i64>,
    /// `torrent` or `usenet`, when known.
    pub protocol: Option<String>,
    pub title_id: Option<i64>,
    pub title_name: Option<String>,
}

/// Which entries of the blocklist to take off. Entries must match every part that is given;
/// with none given, nothing is taken off unless `all` is set.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BlocklistChoice {
    pub ids: Option<Vec<i64>>,
    /// `torrent` or `usenet`.
    pub protocol: Option<String>,
    /// A reason kind as [`Blocked::reason_kind`] gives it.
    pub reason: Option<String>,
    pub all: bool,
}

/// A reason without its details: what comes before the first ": " or " (".
pub fn reason_kind(reason: &str) -> String {
    let end = [reason.find(": "), reason.find(" (")].into_iter().flatten().min().unwrap_or(reason.len());
    reason[..end].trim().to_string()
}

/// What a search ended with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "outcome")]
pub enum SearchOutcome {
    /// A release was chosen and a download was created.
    Grabbed {
        download_id: i64,
        release_title: String,
        /// Why this one and not another, in a sentence, where the codec or the size decided.
        #[serde(skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// Nothing acceptable was found; the item is unavailable and a retry is queued.
    NothingFound { found: usize, retry_in_secs: i64 },
    /// The item is no longer wanted, so nothing was done.
    NotWanted,
    /// Its season is being searched for as one pack by another episode's search: this one
    /// waits for that, and is tried again in a while.
    WaitingForSeason { retry_in_secs: i64 },
}

/// What one search for an item came to.
enum Searched {
    Over(SearchOutcome),
    /// No release was taken, and why.
    Nothing {
        found: usize,
        detail: String,
    },
}

/// What a search of the indexers brought.
#[derive(Debug, Default, Clone, Copy)]
struct Asked {
    found: usize,
    /// How many indexers were asked.
    asked: usize,
    /// How many were not, because of their limit.
    left_out: usize,
    /// How many gave their whole season tonight, so that the episode needs no search of its own.
    served: usize,
}

/// A search for a whole season.
#[derive(Debug, Clone, Copy)]
struct SeasonAsk {
    number: i64,
    /// Not only for its packs: the releases of each episode too, so that it serves so many of them.
    episodes: Option<usize>,
}

impl SeasonAsk {
    fn packs(number: i64) -> Option<Self> {
        Some(Self { number, episodes: None })
    }
}

/// What an episode's search does about its season as one pack.
enum SeasonTurn {
    /// This search looks for the pack; the season is marked as searched.
    Search(SeasonInfo),
    /// Another search of the season looks for the pack right now.
    Wait,
    /// No pack search: the season is airing, or it was searched for today.
    Skip,
}

/// How many failed downloads of one item within an hour pause its grabs.
const FAILURES_BEFORE_PAUSE: i64 = 2;
/// How long the grabs of such an item are paused.
const GRAB_PAUSE_SECS: i64 = 6 * 3600;

/// How long the search of a season by another episode is waited for before going on alone.
const SEASON_SEARCH_WAIT_SECS: i64 = 600;
/// A season is searched for as one pack at most this often.
const SEASON_SEARCH_EVERY_SECS: i64 = 86_400;

/// An item's season, as [`Indexers::season_info`] gives it.
#[derive(Debug, Clone)]
pub struct SeasonInfo {
    pub title_id: i64,
    /// In the numbering releases use: an episode counts with its place in the other ordering of the series, and with
    /// its own number where it has none there.
    pub season: i64,
    /// Its episodes.
    pub episodes: Vec<i64>,
    /// Every episode of it has aired. Only then is it searched for as one pack.
    pub fully_aired: bool,
    /// How many seasons of the series have episodes waiting for a release.
    pub seasons_wanted: usize,
    /// How many episodes the series has, specials left out.
    pub series_episodes: i64,
}

/// A release as judged for an item, ready to be stored.
struct JudgedRelease {
    item_id: i64,
    indexer_id: i64,
    release: newznab::FoundRelease,
    quality: Option<&'static str>,
    group: Option<String>,
    score: i64,
    rejected: Option<String>,
    format_score: i64,
    formats: String,
    protocol: &'static str,
    preferred: String,
    /// It is a pack of the item's whole season, and right for it.
    whole_season: bool,
}

/// How many judged releases are stored in one write. Small, so a slow disk holds the writer,
/// and the page behind it, for a short time only.
const SAVE_BATCH: usize = 25;

/// The custom formats and the scores the item's quality profile gives them.
struct Scoring<'a> {
    formats: Vec<formats::Compiled>,
    scores: &'a std::collections::BTreeMap<i64, i64>,
    min_score: i64,
    /// What the title and then its library prefer, best first.
    preferences: Vec<String>,
    /// What the title and its library require of a release.
    required: Vec<String>,
    forbidden: Vec<String>,
    /// The languages a release may say it is in: those of the setting and the one the title was
    /// made in. `None` takes every language.
    languages: Option<Vec<String>>,
    /// The largest a movie or one episode may be, in bytes. 0 is no limit.
    max_bytes: i64,
    /// The release group the season started with, when the library keeps to it.
    season_group: Option<String>,
    /// The indexers the library prefers, by id, best first.
    indexers: &'a [i64],
    /// The whole season is wanted, so one release that holds it is better than many.
    /// The item's season as one pack, when every episode of it has aired. A pack is then judged
    /// as the season, and taken before single episodes of the same quality.
    season: Option<decision::WantedSeason<'a>>,
    /// Why no pack is taken for this item, when none is: a pack did not hold it before, or most
    /// of its season is on disk already.
    packs_refused: Option<&'static str>,
    /// Where enough of the season lacks the dub that a pack is taken for it.
    dub_season: Option<dub_pack::DubSeason>,
    /// The library requires both sounds, so one that may have lost the original is not taken.
    both_sounds: bool,
    /// The languages that count as the dub of the title.
    dubs: Dubs,
    /// What failed and is kept off.
    resting: rest::Resting,
    /// What the releases are held against, for each item they are judged for.
    beside: std::collections::HashMap<i64, codec::Beside>,
}

/// The languages a release may say it is in: those of the setting and the one the title was
/// made in. `None` takes every language: the setting says `any`, or the title's language is not
/// known yet, and a dub is then better than a wrong refusal.
fn taken_languages(setting: &str, original: Option<&str>) -> Option<Vec<String>> {
    let mut taken: Vec<String> =
        setting.split(',').map(ar_parser::language::language_code).filter(|code| !code.is_empty()).collect();
    if taken.iter().any(|code| code == "any") {
        return None;
    }
    taken.push(ar_parser::language::language_code(original.filter(|code| !code.trim().is_empty())?));
    Some(taken)
}

/// What a search is looking for.
enum Target<'a> {
    Movie(decision::Wanted<'a>),
    Episode(decision::WantedEpisode<'a>),
    Album(decision::WantedAlbum<'a>),
}

#[derive(Clone)]
pub struct Indexers {
    db: Db,
    jobs: Jobs,
    catalog: Catalog,
    lifecycle: Lifecycle,
    http: reqwest::Client,
    /// The site definitions, when the install has a place for them.
    definitions: Option<ar_cardigann::Store>,
    /// The releases of the feeds that were looked at already, so each is judged once.
    seen_in_feeds: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Each indexer's turn: one search at a time on it, whatever number of searches run.
    turns: IndexerTurns,
    /// Set for the searches of a night: when it began. An indexer is sent only so many calls in one.
    night_since: Option<i64>,
    /// Which files lack a dub, once somebody who knows was named.
    lacks_dub: std::sync::Arc<std::sync::OnceLock<dub_pack::LacksDub>>,
}

/// One lane per indexer, holding when its last search started.
type IndexerTurns = std::sync::Arc<
    std::sync::Mutex<std::collections::HashMap<i64, std::sync::Arc<tokio::sync::Mutex<Option<std::time::Instant>>>>>,
>;

/// The least time between the start of two searches of the same indexer.
const INDEXER_PAUSE: std::time::Duration = std::time::Duration::from_secs(2);

/// The newest releases of each indexer, by indexer id.
type Feeds = std::collections::HashMap<i64, Vec<newznab::FoundRelease>>;

/// What a look at the indexers' feeds brought.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FeedReport {
    pub indexers: usize,
    /// Releases that were not seen in an earlier look.
    pub new_releases: usize,
    /// Wanted items a new release could be for.
    pub items: usize,
    pub grabbed: usize,
    /// A dub that came for a file on disk.
    pub dubs: usize,
}

/// Whether a torrent has one seeder or none, by what the indexer says. That one is often gone when it is asked. Nothing said is no
/// reason against it.
fn has_few_seeders(seeders: Option<i64>) -> bool {
    seeders.is_some_and(|seeders| seeders <= 1)
}

/// What a torrent gains for its seeders: nothing for none or one, more for each doubling, at
/// most 40. That is less than a proper gains, so seeders decide only between like releases.
fn seeder_bonus(seeders: Option<i64>) -> i64 {
    let seeders = seeders.unwrap_or(0).max(0) as f64;
    ((seeders + 1.0).log2() * 4.0).round().min(40.0) as i64
}

/// The names worth a search of their own on a site that looks for words: names in Latin
/// letters, and not one that only adds words to a name already chosen ("Overgeared: The Power
/// of Items" is found by "Overgeared"). At most `most`.
/// The words a whole season is asked for by on a site that searches by words: "Name S02",
/// "Name Season 2", and for anime "Name Batch", under the names that differ, up to two.
fn season_words(names: &[&str], season: i64, anime: bool) -> Vec<String> {
    words_to_search(names, 2)
        .into_iter()
        .flat_map(|name| {
            let mut ways = vec![format!("{name} S{season:02}"), format!("{name} Season {season}")];
            if anime {
                ways.push(format!("{name} Batch"));
            }
            ways
        })
        .collect()
}

fn words_to_search<'a>(names: &[&'a str], most: usize) -> Vec<&'a str> {
    let words = |name: &str| -> Vec<String> {
        name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    };
    let mut chosen: Vec<(&str, Vec<String>)> = Vec::new();
    for name in names {
        let these = words(name);
        if these.is_empty() || !name.chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if chosen.iter().any(|(_, kept)| kept.iter().all(|word| these.contains(word))) {
            continue;
        }
        chosen.push((name, these));
        if chosen.len() == most {
            break;
        }
    }
    chosen.into_iter().map(|(name, _)| name).collect()
}

/// How one search of a site names what is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SiteAsk<'a> {
    /// The name and the episode's number counted from the first episode: "Title 55".
    Count(&'a str, i64),
    /// The name with a season and an episode: "Title S03E07".
    Numbered(&'a str, i64, i64),
}

/// The searches an episode costs a site that looks for words, in the order they are made.
///
/// A release is named in one of several ways, and a site finds only the words it is given:
/// "Title 55" does not find "Title S03E07". So each name that differs is asked in each way the
/// episode is written: by its count in an anime library, and by the season and episode of the
/// other ordering of the series when there is one, else of the catalogue's own.
fn site_asks_for_episode<'a>(names: &[&'a str], episode: &decision::WantedEpisode, anime: bool) -> Vec<SiteAsk<'a>> {
    let mut chosen = words_to_search(names, 3);
    if chosen.is_empty() {
        chosen.extend(names.first().copied());
    }
    let (season, number) = episode.alt.unwrap_or((episode.season, episode.episode));
    let mut asks = Vec::new();
    for name in chosen {
        if let Some(count) = episode.absolute.filter(|_| anime) {
            asks.push(SiteAsk::Count(name, count));
        }
        asks.push(SiteAsk::Numbered(name, season, number));
    }
    asks
}

/// The most searches an episode can cost a site: the exact asks, then the title alone under up
/// to two names when they find nothing. A daily limit is checked against this.
fn most_site_calls_for_episode(names: &[&str], episode: &decision::WantedEpisode, anime: bool) -> i64 {
    (site_asks_for_episode(names, episode, anime).len() + words_to_search(names, 2).len()).max(1) as i64
}

/// A name with only its letters and digits, in lower case: how a title and a release are compared loosely.
fn loose(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

impl Indexers {
    pub fn new(db: Db, jobs: Jobs, catalog: Catalog, lifecycle: Lifecycle) -> Self {
        Self {
            db,
            jobs,
            catalog,
            lifecycle,
            http: newznab::http_client(),
            definitions: None,
            seen_in_feeds: Default::default(),
            turns: Default::default(),
            night_since: None,
            lacks_dub: Default::default(),
        }
    }

    /// Read site definitions from `store`, so sites described by a definition can be added.
    pub fn with_definitions(mut self, store: ar_cardigann::Store) -> Self {
        self.definitions = Some(store);
        self
    }

    pub fn definitions(&self) -> Option<&ar_cardigann::Store> {
        self.definitions.as_ref()
    }

    /// Fetch the newest site definitions. Returns how many there are now.
    pub async fn update_definitions(&self) -> IndexerResult<usize> {
        let store = self.definitions.as_ref().ok_or(IndexerError::NotFound("The place for definitions"))?;
        store.update(&self.http).await.map_err(definition_error)
    }

    fn definition_of(&self, indexer: &Indexer) -> IndexerResult<ar_cardigann::Definition> {
        // Every use of a definition goes through here, so the engine always knows the current address.
        ar_cardigann::set_flaresolverr(&self.text_setting("indexers.flaresolverr_url"));
        let id = indexer.definition.as_deref().unwrap_or_default();
        self.definitions.as_ref().and_then(|store| store.get(id)).ok_or_else(|| {
            IndexerError::Invalid(format!("The definition “{id}” is not there. Fetch the site definitions again."))
        })
    }

    /// Add a site that AlphaReign searches by a definition. `url` may be empty: the definition names the site's address.
    pub fn create_site(
        &self,
        name: &str,
        definition_id: &str,
        url: &str,
        config: &std::collections::BTreeMap<String, String>,
    ) -> IndexerResult<Indexer> {
        let url = &self.whole_address(None, url)?;
        Self::check(name, if url.is_empty() { "https://unset" } else { url })?;
        let definition = self
            .definitions
            .as_ref()
            .and_then(|store| store.get(definition_id))
            .ok_or(IndexerError::NotFound("The definition"))?;
        if let Some(reason) = definition.unsupported() {
            return Err(IndexerError::Invalid(format!("AlphaReign cannot use {} yet: {reason}.", definition.name)));
        }
        let inserted = self.db.write().execute(
            "INSERT INTO indexer (name, kind, url, definition, config, created_at) VALUES (?1, 'definition', ?2, ?3, ?4, ?5)
             ON CONFLICT(name) DO NOTHING",
            params![name.trim(), url, definition_id, serde_json::to_string(config).unwrap_or_else(|_| "{}".into()), now()],
        )?;
        if inserted == 0 {
            return Err(IndexerError::Invalid("An indexer with that name already exists.".into()));
        }
        let id: i64 =
            self.db.read()?.query_row("SELECT id FROM indexer WHERE name = ?1", [name.trim()], |r| r.get(0))?;
        self.get(id)
    }

    /// What is saved for a site, for a person to change: the definition, the address, and the
    /// settings. Secret values are left out; their names are given in the second list.
    pub fn site_settings(
        &self,
        id: i64,
    ) -> IndexerResult<(String, std::collections::BTreeMap<String, String>, Vec<String>)> {
        let indexer = self.get(id)?;
        if indexer.kind != "definition" {
            return Err(IndexerError::Invalid("That indexer is not a torrent site with a definition.".into()));
        }
        let definition = self.definition_of(&indexer)?;
        let mut shown = std::collections::BTreeMap::new();
        let mut secrets = Vec::new();
        for (name, value) in &indexer.config {
            if is_secret_setting(&definition, name) {
                if !value.is_empty() {
                    secrets.push(name.clone());
                }
            } else {
                shown.insert(name.clone(), value.clone());
            }
        }
        Ok((definition.id.clone(), shown, secrets))
    }

    /// What was filled in, with each secret that was left empty taken from what is saved.
    fn merged_site_config(
        &self,
        id: i64,
        config: &std::collections::BTreeMap<String, String>,
    ) -> IndexerResult<std::collections::BTreeMap<String, String>> {
        let indexer = self.get(id)?;
        let definition = self.definition_of(&indexer)?;
        let mut merged = config.clone();
        for (name, saved) in &indexer.config {
            let empty = merged.get(name).is_none_or(|value| value.is_empty());
            if empty && is_secret_setting(&definition, name) {
                merged.insert(name.clone(), saved.clone());
            }
        }
        Ok(merged)
    }

    /// Refuse to send saved secrets to a server they were not given for. The addresses the
    /// definition of the site lists are all the site's own.
    fn refuse_secrets_elsewhere(
        &self,
        id: i64,
        url: &str,
        given: &std::collections::BTreeMap<String, String>,
        merged: &std::collections::BTreeMap<String, String>,
    ) -> IndexerResult<()> {
        let indexer = self.get(id)?;
        let definition = self.definition_of(&indexer)?;
        let reused = merged.iter().any(|(name, value)| {
            !value.is_empty() && is_secret_setting(&definition, name) && given.get(name).is_none_or(|v| v.is_empty())
        });
        let known = url.is_empty()
            || same_origin(&indexer.url, url)
            || definition.links.iter().any(|link| same_origin(link, url));
        if reused && !known {
            return Err(IndexerError::Invalid(
                "Enter the password or key again when changing the site's address.".into(),
            ));
        }
        Ok(())
    }

    /// Change a saved site. A secret left empty keeps its saved value.
    pub fn update_site(
        &self,
        id: i64,
        name: &str,
        url: &str,
        config: &std::collections::BTreeMap<String, String>,
    ) -> IndexerResult<Indexer> {
        let url = &self.whole_address(Some(id), url)?;
        Self::check(name, if url.is_empty() { "https://unset" } else { url })?;
        let merged = self.merged_site_config(id, config)?;
        self.refuse_secrets_elsewhere(id, url, config, &merged)?;
        let taken: i64 = self.db.read()?.query_row(
            "SELECT count(*) FROM indexer WHERE name = ?1 COLLATE NOCASE AND id != ?2",
            params![name.trim(), id],
            |r| r.get(0),
        )?;
        if taken > 0 {
            return Err(IndexerError::Invalid("An indexer with that name already exists.".into()));
        }
        // A change is a reason to try a site again that was backing off.
        self.db.write().execute(
            "UPDATE indexer SET name = ?1, url = ?2, config = ?3, failures = 0, disabled_until = NULL, last_error = NULL
              WHERE id = ?4",
            params![name.trim(), url, serde_json::to_string(&merged).unwrap_or_else(|_| "{}".into()), id],
        )?;
        self.get(id)
    }

    /// Check a site and what was filled in for it, without saving: one search must go through.
    pub async fn test_site(
        &self,
        definition_id: &str,
        url: &str,
        config: &std::collections::BTreeMap<String, String>,
        saved: Option<i64>,
    ) -> IndexerResult<usize> {
        let url = &self.whole_address(saved, url)?;
        // For a saved site, secrets that were left empty are the saved ones.
        let merged;
        let config = match saved {
            Some(id) => {
                merged = self.merged_site_config(id, config)?;
                &merged
            }
            None => config,
        };
        let definition = self
            .definitions
            .as_ref()
            .and_then(|store| store.get(definition_id))
            .ok_or(IndexerError::NotFound("The definition"))?;
        ar_cardigann::set_flaresolverr(&self.text_setting("indexers.flaresolverr_url"));
        let query = ar_cardigann::Query { kind: "search".into(), ..Default::default() };
        let found = ar_cardigann::search(&definition, config, Some(url), &query).await.map_err(definition_error)?;
        Ok(found.len())
    }

    /// Before a torrent of a definition site is fetched: find the real download link when the
    /// search gave only the address of the release's page. The link is saved on the release.
    pub async fn resolve_download(&self, download_id: i64) -> IndexerResult<()> {
        let row: Option<(i64, String, Option<i64>)> = self
            .db
            .read()?
            .query_row(
                "SELECT r.id, r.download_url, r.indexer_id FROM download d JOIN release r ON r.id = d.release_id WHERE d.id = ?1",
                [download_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((release_id, address, Some(indexer_id))) = row else { return Ok(()) };
        if address.starts_with("magnet:") {
            return Ok(());
        }
        let Ok(indexer) = self.get(indexer_id) else { return Ok(()) };
        if indexer.kind != "definition" {
            return Ok(());
        }
        let definition = self.definition_of(&indexer)?;
        let link = ar_cardigann::resolve_download(&definition, &indexer.config, Some(&indexer.url), &address)
            .await
            .map_err(definition_error)?;
        if link != address {
            self.db.write().execute("UPDATE release SET download_url = ?1 WHERE id = ?2", params![link, release_id])?;
        }
        // A site with a sign-in gives its torrent files to the signed-in session only.
        if definition.login != "none" && !link.starts_with("magnet:") {
            let file = ar_cardigann::fetch_torrent(&definition, &indexer.config, Some(&indexer.url), &link)
                .await
                .map_err(definition_error)?;
            self.db.write().execute("UPDATE release SET torrent = ?1 WHERE id = ?2", params![file, release_id])?;
        }
        Ok(())
    }

    // ----- indexers ---------------------------------------------------------

    pub fn list(&self) -> IndexerResult<Vec<Indexer>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, kind, url, api_key, enabled, priority, failures, disabled_until, last_error,
                    definition, config, daily_limit, min_seeders, seed_ratio_percent, seed_hours,
                    (SELECT coalesce(sum(calls), 0) FROM indexer_query q WHERE q.indexer_id = indexer.id AND q.at > ?1),
                    (SELECT coalesce(sum(calls), 0) FROM indexer_query q WHERE q.indexer_id = indexer.id AND q.at > ?2),
                    (SELECT count(*) FROM indexer_query q WHERE q.indexer_id = indexer.id AND q.at > ?2 AND q.ok = 0),
                    (SELECT coalesce(avg(ms), 0) FROM indexer_query q WHERE q.indexer_id = indexer.id AND q.at > ?2 AND q.ok = 1)
             FROM indexer ORDER BY priority, name COLLATE NOCASE",
        )?;
        let rows = stmt
            .query_map(params![now() - 86_400, now() - 7 * 86_400], |r| {
                let api_key: String = r.get(4)?;
                Ok(Indexer {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    url: r.get(3)?,
                    has_api_key: !api_key.is_empty(),
                    enabled: r.get(5)?,
                    priority: r.get(6)?,
                    failures: r.get(7)?,
                    disabled_until: r.get(8)?,
                    last_error: r.get(9)?,
                    definition: r.get(10)?,
                    config: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
                    daily_limit: r.get(12)?,
                    min_seeders: r.get(13)?,
                    seed_ratio_percent: r.get(14)?,
                    seed_hours: r.get(15)?,
                    calls_today: r.get(16)?,
                    calls_week: r.get(17)?,
                    failed_week: r.get(18)?,
                    average_ms: r.get::<_, f64>(19)? as i64,
                    api_key,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn get(&self, id: i64) -> IndexerResult<Indexer> {
        self.list()?.into_iter().find(|i| i.id == id).ok_or(IndexerError::NotFound("The indexer"))
    }

    fn check(name: &str, url: &str) -> IndexerResult<()> {
        if name.trim().is_empty() || name.chars().count() > 64 {
            return Err(IndexerError::Invalid("The indexer name must be 1 to 64 characters.".into()));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(IndexerError::Invalid("The address must start with http:// or https://.".into()));
        }
        Ok(())
    }

    /// The address from a form, with the password that is saved for this indexer where the form shows it hidden.
    fn whole_address(&self, id: Option<i64>, url: &str) -> IndexerResult<String> {
        let saved = id.map(|id| self.get(id)).transpose()?.map(|indexer| indexer.url).unwrap_or_default();
        ar_db::address::kept(url, &saved).map_err(|why| IndexerError::Invalid(why.to_string()))
    }

    /// The API key saved for an indexer, to test a change that leaves the key as it is.
    pub fn saved_key(&self, id: i64) -> IndexerResult<String> {
        Ok(self.get(id)?.api_key)
    }

    /// Check an address and key without saving them. `saved` is the indexer this is a change of.
    pub async fn test(&self, kind: &str, url: &str, api_key: &str, saved: Option<i64>) -> IndexerResult<()> {
        let url = &self.whole_address(saved, url)?;
        Self::check("test", url)?;
        match kind {
            "nyaa" => nyaa::test(&self.http, url).await,
            _ => newznab::test(&self.http, url.trim(), api_key.trim()).await,
        }
    }

    /// Add an indexer. `kind` is `newznab` (Usenet) or `torznab` (torrents).
    pub fn create(&self, kind: &str, name: &str, url: &str, api_key: &str) -> IndexerResult<Indexer> {
        let url = &self.whole_address(None, url)?;
        Self::check(name, url)?;
        if !matches!(kind, "newznab" | "torznab" | "nyaa") {
            return Err(IndexerError::Invalid("The kind of an indexer is newznab, torznab or nyaa.".into()));
        }
        let inserted = {
            let conn = self.db.write();
            // Names are unique whatever the case.
            let clash: i64 =
                conn.query_row("SELECT count(*) FROM indexer WHERE name = ?1 COLLATE NOCASE", [name.trim()], |r| {
                    r.get(0)
                })?;
            let n = if clash > 0 {
                0
            } else {
                conn.execute(
                    "INSERT INTO indexer (name, kind, url, api_key, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(name) DO NOTHING",
                    params![name.trim(), kind, url.trim(), api_key.trim(), now()],
                )?
            };
            (n > 0).then(|| conn.last_insert_rowid())
        };
        match inserted {
            Some(id) => self.get(id),
            None => Err(IndexerError::Invalid("An indexer with that name already exists.".into())),
        }
    }

    /// Change an indexer. An empty `api_key` keeps the saved key.
    pub fn update(
        &self,
        id: i64,
        name: &str,
        url: &str,
        api_key: Option<&str>,
        enabled: bool,
    ) -> IndexerResult<Indexer> {
        let current = self.get(id)?;
        let url = &self.whole_address(Some(id), url)?;
        // A site with a definition may have no address of its own: the definition names it.
        let needs_address = current.kind != "definition" || !url.trim().is_empty();
        Self::check(name, if needs_address { url } else { "https://unset" })?;
        let given = api_key.map(str::trim).filter(|k| !k.is_empty());
        // The saved key belongs to the server it was given for.
        if given.is_none() && !current.api_key.is_empty() && !same_origin(&current.url, url) {
            return Err(IndexerError::Invalid("Enter the API key again when changing the indexer's address.".into()));
        }
        let key = given.unwrap_or(&current.api_key);
        // Saving is also how an admin clears a back-off after fixing the cause.
        self.db.write().execute(
            "UPDATE indexer SET name = ?1, url = ?2, api_key = ?3, enabled = ?4, failures = 0,
                    disabled_until = NULL, last_error = NULL WHERE id = ?5",
            params![name.trim(), url.trim(), key, enabled, id],
        )?;
        self.get(id)
    }

    /// Set the limits of an indexer. `None` takes a limit away.
    pub fn set_options(&self, id: i64, options: &IndexerOptions) -> IndexerResult<Indexer> {
        self.get(id)?;
        let within = |value: Option<i64>, most: i64, what: &str| match value {
            Some(value) if !(0..=most).contains(&value) => {
                Err(IndexerError::Invalid(format!("{what} must be between 0 and {most}.")))
            }
            _ => Ok(()),
        };
        within(options.daily_limit, 100_000, "The searches a day")?;
        within(options.min_seeders, 10_000, "The fewest seeders")?;
        within(options.seed_ratio_percent, 10_000, "The seed ratio")?;
        within(options.seed_hours, 100_000, "The seed time")?;
        self.db.write().execute(
            "UPDATE indexer SET daily_limit = ?1, min_seeders = ?2, seed_ratio_percent = ?3, seed_hours = ?4 WHERE id = ?5",
            params![options.daily_limit, options.min_seeders, options.seed_ratio_percent, options.seed_hours, id],
        )?;
        self.get(id)
    }

    /// Queue the job that runs a download: a torrent's own kind, or the Usenet one.
    fn queue_download(&self, download_id: i64, priority: i64) -> IndexerResult<()> {
        let protocol: String =
            self.db.read()?.query_row("SELECT protocol FROM download WHERE id = ?1", [download_id], |r| r.get(0))?;
        let kind = if protocol == "torrent" { JOB_TORRENT } else { JOB_DOWNLOAD };
        self.jobs.enqueue(kind, json!({"downloadId": download_id}), priority)?;
        Ok(())
    }

    /// Note that an indexer was asked: how many calls it cost, how it went and how long it took.
    fn note_query(&self, indexer: &Indexer, calls: i64, ok: bool, found: usize, ms: u128) -> IndexerResult<()> {
        self.db.write().execute(
            "INSERT INTO indexer_query (indexer_id, at, calls, ok, found, ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![indexer.id, now(), calls, ok, found as i64, ms.min(i64::MAX as u128) as i64],
        )?;
        Ok(())
    }

    /// Forget what is older than a month of the notes on how indexers were asked.
    pub fn prune_queries(&self) -> IndexerResult<usize> {
        Ok(self.db.write().execute("DELETE FROM indexer_query WHERE at < ?1", [now() - 30 * 86_400])?)
    }

    pub fn delete(&self, id: i64) -> IndexerResult<()> {
        self.get(id)?;
        self.db.write().execute("DELETE FROM indexer WHERE id = ?1", [id])?;
        Ok(())
    }

    fn mark_failure(&self, indexer: &Indexer, error: &IndexerError) -> IndexerResult<()> {
        let wait = INDEXER_BACKOFF[(indexer.failures as usize).min(INDEXER_BACKOFF.len() - 1)];
        self.db.write().execute(
            "UPDATE indexer SET failures = failures + 1, disabled_until = ?1, last_error = ?2 WHERE id = ?3",
            params![now() + wait, error.to_string(), indexer.id],
        )?;
        tracing::warn!(indexer = %indexer.name, wait, %error, "indexer failed, backing off");
        if matches!(error, IndexerError::LimitReached(_)) {
            self.note_limit(indexer.id)?;
        }
        Ok(())
    }

    /// An indexer said that its limit is reached: a night leaves it alone from then on.
    fn note_limit(&self, indexer_id: i64) -> IndexerResult<()> {
        self.db.write().execute("UPDATE indexer SET limit_at = ?1 WHERE id = ?2", params![now(), indexer_id])?;
        Ok(())
    }

    /// The indexer of a download gives no more files for now.
    pub fn gives_no_more_files(&self, download_id: i64) -> IndexerResult<()> {
        let indexer: Option<Option<i64>> = self
            .db
            .read()?
            .query_row(
                "SELECT r.indexer_id FROM download d JOIN release r ON r.id = d.release_id WHERE d.id = ?1",
                [download_id],
                |r| r.get(0),
            )
            .optional()?;
        indexer.flatten().map_or(Ok(()), |id| self.note_limit(id))
    }

    fn mark_success(&self, indexer: &Indexer) -> IndexerResult<()> {
        if indexer.failures > 0 || indexer.last_error.is_some() {
            self.db.write().execute(
                "UPDATE indexer SET failures = 0, disabled_until = NULL, last_error = NULL WHERE id = ?1",
                [indexer.id],
            )?;
        }
        Ok(())
    }

    // ----- blocklist --------------------------------------------------------

    /// Put a release on the blocklist as `blame` says. See [`Blame`].
    fn block(&self, release_id: i64, reason: &str, blame: Blame) -> IndexerResult<()> {
        if blame == Blame::NotTheRelease {
            return Ok(());
        }
        type Row = (i64, String, String, String, Option<i64>, Option<String>);
        let row: Option<Row> = self
            .db
            .read()?
            .query_row(
                "SELECT item_id, guid, title, download_url, published_at,
                        (SELECT info_hash FROM download WHERE release_id = release.id ORDER BY id DESC LIMIT 1)
                   FROM release WHERE id = ?1",
                [release_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?;
        let Some((item_id, guid, title, link, published_at, hash)) = row else { return Ok(()) };
        let torrent = (blame == Blame::NoPeers).then(|| {
            let known = rest::Torrent::of(&link, &title);
            rest::Torrent { hash: hash.map(|hash| hash.to_lowercase()).or(known.hash), ..known }
        });
        let (key, hash) = torrent.map_or((None, None), |torrent| (Some(torrent.key), torrent.hash));
        let conn = self.db.write();
        let earlier: i64 = conn.query_row(
            "SELECT count(*) FROM blocklist WHERE rule_key IS NULL
                AND (guid = ?1 OR (info_hash IS NOT NULL AND info_hash = ?2) OR (item_id = ?3 AND torrent_key = ?4))",
            params![guid, hash, item_id, key],
            |r| r.get(0),
        )?;
        let for_good = blame == Blame::Release || earlier + 1 >= MOMENT_FAILURES_FOR_GOOD;
        let reason = match blame {
            Blame::Release => reason.to_string(),
            _ if for_good => format!("{reason} (it failed {} times)", earlier + 1),
            _ => reason.to_string(),
        };
        let until = (!for_good).then(|| now() + rest::rest_for(blame, published_at));
        conn.execute(
            "INSERT INTO blocklist (item_id, guid, release_title, reason, at, until, protocol, torrent_key, info_hash)
             SELECT item_id, guid, title, ?1, ?2, ?3, protocol, ?4, ?5 FROM release WHERE id = ?6",
            params![reason, now(), until, key, hash, release_id],
        )?;
        if for_good {
            conn.execute(
                "UPDATE release SET rejected_reason = ?1 WHERE id = ?2",
                params![format!("It failed to download: {reason}"), release_id],
            )?;
        } else {
            // It may be taken again once the block has run out.
            conn.execute("UPDATE release SET grabbed_at = NULL WHERE id = ?1", [release_id])?;
        }
        Ok(())
    }

    /// A file rule does not want the release a file of this item came from, or was to come from. It is
    /// kept off for this item only, and at every indexer: the entry knows it by its name.
    pub fn block_by_rule(&self, item_id: i64, release_title: &str, reason: &str) -> IndexerResult<()> {
        let key = name_key(release_title);
        if key.is_empty() {
            return Ok(());
        }
        let conn = self.db.write();
        conn.execute(
            "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol, rule_key)
             SELECT ?1, coalesce((SELECT guid FROM release WHERE item_id = ?1 AND title = ?2 LIMIT 1), ''), ?2, ?3, ?4,
                    (SELECT protocol FROM release WHERE item_id = ?1 AND title = ?2 LIMIT 1), ?5
              WHERE NOT EXISTS (SELECT 1 FROM blocklist WHERE item_id = ?1 AND rule_key = ?5)",
            params![item_id, release_title, reason, now(), key],
        )?;
        conn.execute(
            "UPDATE release SET rejected_reason = ?1 WHERE item_id = ?2 AND title = ?3",
            params![format!("{BLOCKED_BY_RULE}{reason}"), item_id, release_title],
        )?;
        Ok(())
    }

    /// Take what the rules put on the blocklist for an item off it: all of it, or one release.
    pub fn unblock_by_rule(&self, item_id: i64, release_title: Option<&str>) -> IndexerResult<()> {
        let key = release_title.map(name_key);
        let conn = self.db.write();
        conn.execute(
            "DELETE FROM blocklist WHERE item_id = ?1 AND rule_key IS NOT NULL AND (?2 IS NULL OR rule_key = ?2)",
            params![item_id, key],
        )?;
        let mut stmt =
            conn.prepare("SELECT id, title FROM release WHERE item_id = ?1 AND rejected_reason LIKE ?2 || '%'")?;
        let rejected: Vec<(i64, String)> = stmt
            .query_map(params![item_id, BLOCKED_BY_RULE], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, title) in rejected {
            if key.as_ref().is_none_or(|key| *key == name_key(&title)) {
                conn.execute("UPDATE release SET rejected_reason = NULL, grabbed_at = NULL WHERE id = ?1", [id])?;
            }
        }
        Ok(())
    }

    /// Releases that failed and will not be taken again, newest first.
    pub fn blocklist(&self, limit: i64) -> IndexerResult<Vec<Blocked>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT b.id, b.release_title, b.reason, b.at, t.id, t.name, b.until, b.protocol
             FROM blocklist b LEFT JOIN item i ON i.id = b.item_id LEFT JOIN title t ON t.id = i.title_id
             ORDER BY b.id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map([limit], |r| {
                let reason: String = r.get(2)?;
                Ok(Blocked {
                    id: r.get(0)?,
                    release_title: r.get(1)?,
                    reason_kind: reason_kind(&reason),
                    reason,
                    at: r.get(3)?,
                    title_id: r.get(4)?,
                    title_name: r.get(5)?,
                    until: r.get(6)?,
                    protocol: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Take the chosen entries off the blocklist; their releases may be taken again. Returns how
    /// many entries went.
    pub fn clear_blocklist(&self, choice: &BlocklistChoice) -> IndexerResult<usize> {
        if choice.ids.is_none() && choice.protocol.is_none() && choice.reason.is_none() && !choice.all {
            return Err(IndexerError::Invalid("Choose what to take off the blocklist.".into()));
        }
        let ids = choice.ids.as_ref().map(|ids| serde_json::to_string(ids).unwrap_or_else(|_| "[]".into()));
        self.unblock_rules_of(choice, ids.as_deref())?;
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS unblocked (guid TEXT); DELETE FROM unblocked;")?;
        let chosen = "(?1 IS NULL OR id IN (SELECT value FROM json_each(?1)))
             AND (?2 IS NULL OR protocol = ?2)
             AND (?3 IS NULL OR reason = ?3 OR reason LIKE ?3 || ': %' OR reason LIKE ?3 || ' (%')";
        tx.execute(
            &format!("INSERT INTO unblocked (guid) SELECT guid FROM blocklist WHERE {chosen}"),
            params![ids, choice.protocol, choice.reason],
        )?;
        let removed =
            tx.execute(&format!("DELETE FROM blocklist WHERE {chosen}"), params![ids, choice.protocol, choice.reason])?;
        // A release that is off the list altogether may be taken again.
        tx.execute(
            "UPDATE release SET rejected_reason = NULL, grabbed_at = NULL
              WHERE guid IN (SELECT guid FROM unblocked) AND guid NOT IN (SELECT guid FROM blocklist)
                AND rejected_reason LIKE 'It failed to download:%'",
            [],
        )?;
        tx.execute("DELETE FROM unblocked", [])?;
        tx.commit()?;
        Ok(removed)
    }

    /// The releases kept off by a rule that go with this choice may be taken again too.
    fn unblock_rules_of(&self, choice: &BlocklistChoice, ids: Option<&str>) -> IndexerResult<()> {
        let rows: Vec<(i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT item_id, release_title FROM blocklist
                  WHERE rule_key IS NOT NULL AND item_id IS NOT NULL AND (?1 IS NULL OR id IN (SELECT value FROM json_each(?1)))
                    AND (?2 IS NULL OR protocol = ?2)
                    AND (?3 IS NULL OR reason = ?3 OR reason LIKE ?3 || ': %' OR reason LIKE ?3 || ' (%')",
            )?;
            stmt.query_map(params![ids, choice.protocol, choice.reason], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let conn = self.db.write();
        for (item_id, title) in rows {
            conn.execute(
                "UPDATE release SET rejected_reason = NULL, grabbed_at = NULL
                  WHERE item_id = ?1 AND title = ?2 AND rejected_reason LIKE ?3 || '%'",
                params![item_id, title, BLOCKED_BY_RULE],
            )?;
        }
        Ok(())
    }

    /// Take a release off the blocklist so it may be tried again.
    pub fn unblock(&self, id: i64) -> IndexerResult<()> {
        let by_rule: Option<(Option<i64>, String)> = self
            .db
            .read()?
            .query_row(
                "SELECT item_id, release_title FROM blocklist WHERE id = ?1 AND rule_key IS NOT NULL",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((item_id, title)) = by_rule {
            if let Some(item_id) = item_id {
                self.unblock_by_rule(item_id, Some(&title))?;
            }
            self.db.write().execute("DELETE FROM blocklist WHERE id = ?1", [id])?;
            return Ok(());
        }
        let entry: Option<(Option<i64>, String)> = self
            .db
            .read()?
            .query_row("SELECT item_id, guid FROM blocklist WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let (item_id, guid) = entry.ok_or(IndexerError::NotFound("The blocklist entry"))?;
        let conn = self.db.write();
        self.forget_failure(&conn, item_id, &guid)?;
        // The stored release is allowed again until the next search judges it afresh.
        conn.execute(
            "UPDATE release SET rejected_reason = NULL, grabbed_at = NULL
             WHERE guid = ?1 AND rejected_reason LIKE 'It failed to download:%'",
            [&guid],
        )?;
        Ok(())
    }

    // ----- custom formats ---------------------------------------------------

    pub fn custom_formats(&self) -> IndexerResult<Vec<CustomFormat>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare("SELECT id, name, conditions FROM custom_format ORDER BY name COLLATE NOCASE")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CustomFormat {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    conditions: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Create a custom format, or change the one with `id`.
    pub fn save_custom_format(&self, id: Option<i64>, format: &CustomFormat) -> IndexerResult<CustomFormat> {
        format.compile().map_err(IndexerError::Invalid)?;
        let name = format.name.trim();
        let conditions = serde_json::to_string(&format.conditions).unwrap_or_else(|_| "[]".into());
        let saved = {
            let conn = self.db.write();
            let clash: i64 = conn.query_row(
                "SELECT count(*) FROM custom_format WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                params![name, id.unwrap_or(0)],
                |r| r.get(0),
            )?;
            if clash > 0 {
                return Err(IndexerError::Invalid("A custom format with that name already exists.".into()));
            }
            match id {
                Some(id) => {
                    if conn.execute(
                        "UPDATE custom_format SET name = ?1, conditions = ?2 WHERE id = ?3",
                        params![name, conditions, id],
                    )? == 0
                    {
                        return Err(IndexerError::NotFound("The custom format"));
                    }
                    id
                }
                None => {
                    conn.execute(
                        "INSERT INTO custom_format (name, conditions, created_at) VALUES (?1, ?2, ?3)",
                        params![name, conditions, now()],
                    )?;
                    conn.last_insert_rowid()
                }
            }
        };
        self.custom_formats()?.into_iter().find(|f| f.id == saved).ok_or(IndexerError::NotFound("The custom format"))
    }

    pub fn delete_custom_format(&self, id: i64) -> IndexerResult<()> {
        if self.db.write().execute("DELETE FROM custom_format WHERE id = ?1", [id])? == 0 {
            return Err(IndexerError::NotFound("The custom format"));
        }
        Ok(())
    }

    fn compiled_formats(&self) -> IndexerResult<Vec<formats::Compiled>> {
        // A format that no longer compiles (saved by an older version) is skipped, not fatal.
        Ok(self.custom_formats()?.iter().filter_map(|f| f.compile().ok()).collect())
    }

    /// What AlphaReign reads from a release name, and which custom formats it matches.
    /// For trying out a name or a pattern.
    pub fn explain_name(&self, name: &str, size_bytes: i64) -> IndexerResult<serde_json::Value> {
        let episode = ar_parser::parse_episode(name);
        let movie = ar_parser::parse_movie(name);
        let parsed = episode.as_ref().map(|e| &e.release).or(movie.as_ref());
        let matched: Vec<String> = self
            .compiled_formats()?
            .iter()
            .filter(|f| f.matches(name, parsed, size_bytes))
            .map(|f| f.name.clone())
            .collect();
        Ok(json!({
            "quality": ar_parser::parse_quality(name),
            "movie": movie,
            "episode": episode,
            "formats": matched,
        }))
    }

    // ----- releases ---------------------------------------------------------

    pub fn releases(&self, item_id: i64) -> IndexerResult<Vec<Release>> {
        let mut releases = self.stored_releases(item_id)?;
        if releases.is_empty() {
            return Ok(Vec::new());
        }
        // What was stored with it is from the last search, and something may have failed or be over since.
        let resting = self.resting(item_id)?;
        for (r, guid, link) in &mut releases {
            if r.rejected_reason.as_deref().is_none_or(|why| why.starts_with(rest::RESTS)) {
                r.rejected_reason = resting.why(guid, link, &r.title);
            }
        }
        let mut releases: Vec<Release> = releases.into_iter().map(|(release, ..)| release).collect();
        let incomplete = self.incomplete_groups(item_id)?;
        let likely_incomplete = |r: &Release| {
            r.protocol == "usenet"
                && !incomplete.is_empty()
                && preferences::group_of(&r.title, r.release_group.as_deref())
                    .is_some_and(|group| incomplete.iter().any(|known| preferences::same_group(known, &group)))
        };
        let beside = self.beside(item_id)?;
        let is_whole = |r: &Release| r.preferred.iter().any(|p| p == preferences::WHOLE_SEASON);
        let episodes = match releases.iter().any(is_whole) {
            true => self.season_info(item_id)?.map(|info| info.episodes.len() as i64),
            false => None,
        };
        for r in releases.iter_mut().filter(|r| r.rejected_reason.is_none()) {
            let fails = likely_incomplete(r);
            let bytes = match r.pack {
                true if is_whole(r) => episodes.map(|episodes| r.size_bytes / episodes.max(1)),
                true => None,
                false => Some(r.size_bytes),
            };
            let behind = beside.behind(&r.title, r.quality.as_deref(), bytes);
            r.behind = beside.sentence(behind, bytes);
            if !behind.small && r.behind.is_none() && r.protocol == "torrent" && has_few_seeders(r.seeders) {
                r.behind = Some(codec::likely_to_fail("the indexer knows of one seeder at most, who is often gone"));
            }
            // One that is much smaller stands behind the others of its quality as it is.
            if fails && !behind.small {
                r.score -= preferences::LIKELY_TO_FAIL;
                let why = "other episodes of this season from the same group were incomplete a short while ago";
                r.behind.get_or_insert_with(|| codec::likely_to_fail(why));
            }
        }
        releases.sort_by_key(|r| (r.rejected_reason.is_some(), std::cmp::Reverse(r.score)));
        Ok(releases)
    }

    /// The releases of an item as they were stored, each with its guid and its link.
    fn stored_releases(&self, item_id: i64) -> IndexerResult<Vec<(Release, String, String)>> {
        let sql = "SELECT title_id FROM item WHERE id = ?1";
        let title_id: Option<i64> = self.db.read()?.query_row(sql, [item_id], |r| r.get(0)).optional()?;
        let dubs = title_id.map(|id| self.dubs_of(id)).transpose()?.unwrap_or_default();
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT r.id, r.item_id, i.name, r.title, r.size_bytes, r.published_at, r.quality, r.release_group,
                    r.score, r.rejected_reason, r.grabbed_at, r.format_score, r.formats, r.preferred,
                    r.protocol, r.seeders, r.info_url, r.freeleech, (SELECT kind FROM item WHERE id = r.item_id),
                    r.guid, r.download_url
             FROM release r LEFT JOIN indexer i ON i.id = r.indexer_id
             WHERE r.item_id = ?1 ORDER BY (r.rejected_reason IS NOT NULL), r.score DESC, r.published_at DESC, r.id",
        )?;
        let rows = stmt
            .query_map([item_id], |r| {
                let release = Release {
                    id: r.get(0)?,
                    item_id: r.get(1)?,
                    indexer_name: r.get(2)?,
                    title: r.get(3)?,
                    size_bytes: r.get(4)?,
                    published_at: r.get(5)?,
                    quality: r.get(6)?,
                    release_group: r.get(7)?,
                    score: r.get(8)?,
                    behind: None,
                    other_episode: r.get::<_, Option<String>>(9)?.as_deref().is_some_and(decision::is_another_episode),
                    rejected_reason: r.get(9)?,
                    grabbed_at: r.get(10)?,
                    format_score: r.get(11)?,
                    formats: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
                    preferred: serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or_default(),
                    pack: is_pack(&r.get::<_, String>(3)?),
                    protocol: r.get(14)?,
                    seeders: r.get(15)?,
                    info_url: r.get(16)?,
                    freeleech: r.get(17)?,
                    said: match r.get::<_, Option<String>>(18)?.as_deref() {
                        Some("album") => said::Said::default(),
                        _ => said::Said::by(&r.get::<_, String>(3)?, &dubs),
                    },
                };
                Ok((release, r.get(19)?, r.get(20)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Search every usable indexer for an item, store what was found, and grab the best release.
    pub async fn search_item(&self, item_id: i64, attempt: usize) -> IndexerResult<SearchOutcome> {
        self.search_item_with(item_id, attempt, false).await
    }

    /// The same; `by_hand` is a person's "search now", which goes ahead also while the item's
    /// grabs are paused after failed downloads.
    pub async fn search_item_with(&self, item_id: i64, attempt: usize, by_hand: bool) -> IndexerResult<SearchOutcome> {
        match self.search_item_now(item_id, attempt, by_hand).await {
            // The title was removed while the search ran: there is nothing left to search for.
            Err(_) if self.lifecycle.item_state(item_id).is_err() => Ok(SearchOutcome::NotWanted),
            other => other,
        }
    }

    async fn search_item_now(&self, item_id: i64, attempt: usize, by_hand: bool) -> IndexerResult<SearchOutcome> {
        let (found, detail) = match self.search_once(item_id, attempt, by_hand).await? {
            Searched::Over(outcome) => return Ok(outcome),
            Searched::Nothing { found, detail } => (found, detail),
        };
        // Said once, at the first try, and not again at each retry.
        if attempt == 0 {
            let named: Option<(i64, String)> = self
                .db
                .read()?
                .query_row(
                    "SELECT t.id, t.name FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
                    [item_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((title_id, name)) = named {
                self.lifecycle.record(
                    "unavailable",
                    Some(title_id),
                    Some(item_id),
                    None,
                    &format!("No release was found for {name}. {detail}"),
                )?;
            }
        }
        self.lifecycle.transition(item_id, ItemState::Unavailable, Some(&detail))?;
        let retry_in_secs = SEARCH_BACKOFF[attempt.min(SEARCH_BACKOFF.len() - 1)];
        self.jobs.enqueue_at(
            JOB_SEARCH_ITEM,
            json!({"itemId": item_id, "attempt": attempt + 1}),
            0,
            now() + retry_in_secs,
        )?;
        Ok(SearchOutcome::NothingFound { found, retry_in_secs })
    }

    /// Search for an item once and take the best release. When there is none, why; what follows from that is the
    /// caller's: a search of the night leaves the item, and its next retry, as they are.
    async fn search_once(&self, item_id: i64, attempt: usize, by_hand: bool) -> IndexerResult<Searched> {
        let over = |outcome| Ok(Searched::Over(outcome));
        let by_night = self.night_since.is_some();
        // Left alone until its takeover (docs/takeover.md).
        if hands_off::item(&self.db, item_id)? {
            return over(SearchOutcome::NotWanted);
        }
        match self.lifecycle.item_state(item_id)? {
            ItemState::Wanted | ItemState::Unavailable => {}
            _ => return over(SearchOutcome::NotWanted),
        }
        if !by_hand && let Some(until) = self.grabs_paused_until(item_id)? {
            if by_night {
                let detail = "Two downloads failed within an hour; it waits for some hours.".to_string();
                return Ok(Searched::Nothing { found: 0, detail });
            }
            return over(self.hold_for_pause(item_id, until, attempt)?);
        }
        // A download of its own is on its way: nothing to search for, and the item must not be
        // called unavailable meanwhile.
        if self.has_download_on_its_way(item_id)? {
            return over(SearchOutcome::NotWanted);
        }
        // A season pack that is on its way for another episode brings this one too.
        if let Some(outcome) = self.join_running_pack(item_id)? {
            return over(outcome);
        }
        // A season that has aired is first searched for as one pack, once for all its episodes.
        // The pack and the single episodes are then judged together: quality first, and at the
        // same quality the pack. No pack, or a worse one: the single episode is taken at once.
        let claimed = match self.claim_season_search(item_id)? {
            SeasonTurn::Search(info) => {
                // What is found is kept for the episodes that lack the dub too: a pack brings it for them.
                let also = self.dub_season(item_id)?.map(|season| season.lacking).unwrap_or_default();
                if let Err(error) = self.find_and_store(item_id, None, SeasonAsk::packs(info.season), &also).await {
                    self.season_search_done(&info)?;
                    return Err(error);
                }
                Some(info)
            }
            SeasonTurn::Wait if by_night => None,
            SeasonTurn::Wait => {
                let retry_in_secs = 60;
                self.jobs.enqueue_at(
                    JOB_SEARCH_ITEM,
                    json!({"itemId": item_id, "attempt": attempt}),
                    10,
                    now() + retry_in_secs,
                )?;
                return over(SearchOutcome::WaitingForSeason { retry_in_secs });
            }
            SeasonTurn::Skip => None,
        };
        let searched = match self.find_and_store(item_id, None, None, &[]).await {
            Ok(counts) => self.grab_best(item_id).map(|grabbed| (counts, grabbed)),
            Err(error) => Err(error),
        };
        if let Some(info) = &claimed {
            self.season_search_done(info)?;
        }
        let (Asked { found, asked, left_out, .. }, grabbed) = searched?;
        if let Some(outcome) = grabbed {
            return over(outcome);
        }
        // Counted as the title page counts them: the releases stored for this episode, not the
        // ones a wider search brought for other episodes.
        let of_this = self.releases(item_id)?.iter().filter(|r| !r.other_episode).count();
        let detail = if asked == 0 && left_out > 0 && by_night {
            night::NOT_REACHED.to_string()
        } else if asked == 0 {
            "No indexer is set up or all are backing off after errors.".to_string()
        } else if found == 0 {
            "The indexers have no release for this title yet.".to_string()
        } else if of_this == 0 {
            "Releases were found, but none is the right one. Open the title to see them.".to_string()
        } else {
            format!(
                "{of_this} {} for it {} found, but none is allowed. Open the title to see why.",
                if of_this == 1 { "release" } else { "releases" },
                if of_this == 1 { "was" } else { "were" }
            )
        };
        Ok(Searched::Nothing { found, detail })
    }

    /// Look at the newest releases of every indexer, once for all wanted items, and take what
    /// is wanted. A new release is found this way within minutes, and it costs each indexer one
    /// call however many items wait. `lacking`: items on disk whose file waits for a dub; one that is there
    /// now is taken for them too.
    pub async fn poll_feeds(&self, lacking: &[i64]) -> IndexerResult<FeedReport> {
        let mut report = FeedReport::default();
        let mut feeds = Feeds::new();
        let categories = [MOVIE_CATEGORIES, TV_CATEGORIES, MUSIC_CATEGORIES].join(",");
        for indexer in self.list()? {
            if !indexer.enabled || indexer.disabled_until.is_some_and(|until| until > now()) {
                continue;
            }
            // A site with a definition has no feed that can be asked for in one way.
            if indexer.kind == "definition" || indexer.daily_limit.is_some_and(|limit| indexer.calls_today + 1 > limit)
            {
                continue;
            }
            let turn = self.indexer_turn(indexer.id).await;
            let fresh = self.get(indexer.id).ok();
            if fresh.is_some_and(|f| f.daily_limit.is_some_and(|limit| f.calls_today + 1 > limit)) {
                continue;
            }
            let started = std::time::Instant::now();
            let result = if indexer.kind == "nyaa" {
                nyaa::search(&self.http, &indexer.url, &[String::new()], nyaa::Section::Anime).await
            } else {
                newznab::latest(&self.http, &indexer.url, &indexer.api_key, &categories).await
            };
            let noted = self.note_query(
                &indexer,
                1,
                result.is_ok(),
                result.as_ref().map_or(0, Vec::len),
                started.elapsed().as_millis(),
            );
            drop(turn);
            noted?;
            match result {
                Ok(releases) => {
                    self.mark_success(&indexer)?;
                    report.indexers += 1;
                    let mut seen = self.seen_in_feeds.lock().unwrap_or_else(|p| p.into_inner());
                    // The note of what was seen is not kept for ever.
                    if seen.len() > 50_000 {
                        seen.clear();
                    }
                    let fresh: Vec<newznab::FoundRelease> =
                        releases.into_iter().filter(|r| seen.insert(format!("{}:{}", indexer.id, r.guid))).collect();
                    report.new_releases += fresh.len();
                    feeds.insert(indexer.id, fresh);
                }
                Err(error) => self.mark_failure(&indexer, &error)?,
            }
        }
        if report.new_releases == 0 {
            return Ok(report);
        }
        let names: Vec<String> = feeds.values().flatten().map(|r| loose(&r.title)).collect();
        // The items that wait for a release, with every name their title goes by.
        let waiting: Vec<(i64, i64, bool)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id, title_id, 0 FROM item WHERE state IN ('wanted', 'unavailable')
                    AND id NOT IN (SELECT item_id FROM hands_off) ORDER BY title_id LIMIT 2000",
            )?;
            let mut waiting: Vec<(i64, i64, bool)> =
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            let mut stmt = conn.prepare(
                "SELECT id, title_id, 1 FROM item WHERE id IN (SELECT value FROM json_each(?1)) AND state = 'on_disk'
                    AND id NOT IN (SELECT item_id FROM hands_off)",
            )?;
            waiting.extend(
                stmt.query_map([json!(lacking).to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            );
            waiting
        };
        let mut could_be: std::collections::HashMap<i64, bool> = std::collections::HashMap::new();
        for (item_id, title_id, lacks_dub) in waiting {
            let hit = match could_be.get(&title_id) {
                Some(hit) => *hit,
                None => {
                    let title = self.catalog.title(title_id)?;
                    let hit = std::iter::once(&title.name)
                        .chain(title.original_name.iter())
                        .chain(title.aliases.iter())
                        .map(|name| loose(name))
                        .filter(|name| name.chars().count() >= 3)
                        .any(|name| names.iter().any(|release| release.contains(&name)));
                    could_be.insert(title_id, hit);
                    hit
                }
            };
            if !hit {
                continue;
            }
            report.items += 1;
            if lacks_dub {
                if self.may_better(item_id)?.is_some() {
                    continue;
                }
                self.find_and_store(item_id, Some(&feeds), None, &[]).await?;
                if self.take_better(item_id, Wish::Dub, false)?.is_some() {
                    report.dubs += 1;
                }
                continue;
            }
            if !matches!(self.lifecycle.item_state(item_id), Ok(ItemState::Wanted | ItemState::Unavailable)) {
                continue;
            }
            self.find_and_store(item_id, Some(&feeds), None, &[]).await?;
            if matches!(self.grab_best(item_id)?, Some(SearchOutcome::Grabbed { .. })) {
                report.grabbed += 1;
            }
        }
        Ok(report)
    }

    /// Ask every usable indexer for an item and store each release with its verdict.
    /// Returns how many releases were found and how many indexers were asked.
    ///
    /// With `feeds` no indexer is asked: the releases each one's feed gave are judged instead.
    /// Search the indexers for the item and store what they have. With `pack_season`, the
    /// season is searched for as one pack instead of the single episode; the packs found are then
    /// stored for the episodes of `also` too, and the releases of each when it is a search for all of them.
    async fn find_and_store(
        &self,
        item_id: i64,
        feeds: Option<&Feeds>,
        pack_season: Option<SeasonAsk>,
        also: &[i64],
    ) -> IndexerResult<Asked> {
        type Row = (
            i64,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
        );
        let (title_id, library_id, season, episode, item_runtime, item_kind, item_name, item_date, absolute): Row = self.db.read()?.query_row(
            "SELECT t.id, t.library_id, i.season_number, i.episode_number, i.runtime_minutes, i.kind, i.name, i.air_date,
                    i.absolute_number
                 FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
            [item_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
        )?;
        let alt: Option<(i64, i64)> = self
            .db
            .read()?
            .query_row("SELECT alt_season, alt_episode FROM item WHERE id = ?1", [item_id], |r| {
                Ok(r.get::<_, Option<i64>>(0)?.zip(r.get::<_, Option<i64>>(1)?))
            })
            .optional()?
            .flatten();
        let title = self.catalog.title(title_id)?;
        let album_name = item_name.unwrap_or_default();
        let library = self.catalog.library(library_id.ok_or(IndexerError::NotFound("The title's library"))?)?;
        // The title's own profile when it has one, else its library's.
        let profile = self.catalog.effective_quality_profile(title_id)?;
        let mut names = vec![title.name.as_str()];
        names.extend(title.original_name.as_deref().filter(|n| *n != title.name));
        names.extend(title.aliases.iter().map(String::as_str));
        // An episode is searched and judged as an episode; everything else as a movie.
        let wanted = match (title.kind.as_str(), season, episode) {
            ("artist", _, _) if item_kind == "album" => Target::Album(decision::WantedAlbum {
                artist: &title.name,
                album: &album_name,
                year: item_date.as_deref().and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()),
            }),
            ("series", Some(season), Some(episode)) => Target::Episode(decision::WantedEpisode {
                names: &names,
                year: title.year,
                qualities: &profile.qualities,
                season,
                episode,
                runtime_minutes: item_runtime.or(title.runtime_minutes),
                // Only in an anime library are names without a season read as episode counts.
                absolute: absolute.filter(|_| library.kind == "anime" && library.type_settings.absolute_numbers),
                alt,
                air_date: item_date.as_deref(),
            }),
            _ => Target::Movie(decision::Wanted {
                names: &names,
                year: title.year,
                qualities: &profile.qualities,
                runtime_minutes: item_runtime.or(title.runtime_minutes),
            }),
        };
        let packs_refused = match &wanted {
            Target::Episode(_) => self.packs_refused(item_id)?,
            _ => None,
        };
        let scoring = Scoring {
            formats: self.compiled_formats()?,
            scores: &profile.format_scores,
            min_score: profile.min_format_score,
            // The title's own list comes before its library's.
            preferences: title.preferences.iter().cloned().chain(library.release_preferences()).collect(),
            required: title.required.iter().cloned().chain(library.release_required()).collect(),
            forbidden: title.forbidden.iter().chain(&library.forbidden).cloned().collect(),
            languages: match &wanted {
                Target::Album(_) => None,
                _ => taken_languages(
                    &self.catalog.settings().get_text("releases.languages"),
                    title.original_language.as_deref(),
                ),
            },
            max_bytes: match &wanted {
                Target::Album(_) => 0,
                // The library's own limit goes before the one for all.
                _ if library.type_settings.max_gb.is_some() => library.type_settings.max_gb.unwrap_or(0),
                Target::Episode(_) => self.catalog.settings().get_int("releases.max_episode_gb"),
                Target::Movie(_) => self.catalog.settings().get_int("releases.max_movie_gb"),
            }
            .max(0)
                * 1_073_741_824,
            season_group: if library.same_group { self.season_group(item_id)? } else { None },
            indexers: &library.indexers,
            packs_refused,
            dub_season: match &wanted {
                Target::Episode(_) => self.dub_season(item_id)?,
                _ => None,
            },
            dubs: self.dubs_of(title_id)?,
            resting: self.resting(item_id)?,
            both_sounds: library.kind == "anime" && library.type_settings.dual_audio == "require",
            beside: std::iter::once(&item_id)
                .chain(also)
                .map(|id| Ok((*id, self.beside(*id)?)))
                .collect::<IndexerResult<_>>()?,
            season: match (&wanted, self.season_info(item_id)?) {
                (Target::Episode(e), Some(info))
                    if info.fully_aired && packs_refused.is_none_or(|why| why == PACK_BRINGS_LITTLE) =>
                {
                    Some(decision::WantedSeason {
                        names: &names,
                        year: title.year,
                        qualities: &profile.qualities,
                        season: info.season,
                        episodes: info.episodes.len() as i64,
                        series_episodes: info.series_episodes,
                        seasons_wanted: info.seasons_wanted,
                        runtime_minutes: e.runtime_minutes,
                        max_episode_bytes: library
                            .type_settings
                            .max_gb
                            .unwrap_or_else(|| self.catalog.settings().get_int("releases.max_episode_gb"))
                            .max(0)
                            * 1_073_741_824,
                    })
                }
                _ => None,
            },
        };

        let Asked { mut found, mut asked, mut left_out, mut served } = Asked::default();
        let for_each = pack_season.is_some_and(|season| season.episodes.is_some());
        let mut asks: Vec<(Indexer, i64)> = Vec::new();
        for indexer in self.list()? {
            if !indexer.enabled || indexer.disabled_until.is_some_and(|until| until > now()) {
                continue;
            }
            // A library can keep its searches to the indexers it chose.
            if library.indexers_only && !library.indexers.contains(&indexer.id) {
                continue;
            }
            if let Some(feeds) = feeds {
                let mut judged = Vec::new();
                for release in feeds.get(&indexer.id).into_iter().flatten() {
                    // Only a release that names the title is worth judging.
                    let release_name = loose(&release.title);
                    if names
                        .iter()
                        .map(|name| loose(name))
                        .any(|name| name.chars().count() >= 3 && release_name.contains(&name))
                    {
                        found += 1;
                        judged.push(self.judge(item_id, &indexer, release, &wanted, &scoring)?);
                    }
                }
                self.save_judged(&judged)?;
                asked += 1;
                continue;
            }
            // One search for the season serves each of its episodes, and is made once a night.
            if (pack_season.is_none() || for_each)
                && let Some(whole) = self.served_tonight(item_id, indexer.id)?
                && (whole || for_each)
            {
                served += 1;
                continue;
            }
            // How many calls this search costs the indexer: one for each name or way it is asked.
            let calls = match (&wanted, indexer.kind.as_str()) {
                _ if pack_season.is_some() => match indexer.kind.as_str() {
                    "newznab" | "torznab" => 2,
                    "nyaa" => season_words(&names, 0, library.kind == "anime").len() as i64,
                    _ => words_to_search(&names, 2).len().max(1) as i64,
                },
                (Target::Album(_), _) => 1,
                (Target::Episode(e), "definition") => most_site_calls_for_episode(&names, e, library.kind == "anime"),
                (_, "definition") => names.len().clamp(1, 3) as i64,
                (Target::Episode(e), "nyaa") => {
                    words_to_search(&names, 3).len().max(1) as i64
                        * (1 + i64::from(e.alt.is_some()) + i64::from(e.absolute.is_some()))
                }
                (_, "nyaa") => names.len().clamp(1, 4) as i64,
                (Target::Episode(e), _) if e.absolute.is_some() => 1 + words_to_search(&names, 4).len() as i64,
                _ => 1,
            };
            // At night every call that is left is used: a search ends with what it has when none is.
            let calls = if self.night_since.is_some() { 1 } else { calls };
            if self.is_used_up(&indexer, calls)? {
                tracing::debug!(indexer = %indexer.name, "its calls are used up; the indexer is left out");
                left_out += 1;
                continue;
            }
            asked += 1;
            asks.push((indexer, calls));
        }
        // The indexers are asked side by side. Each one answers one search at a time, with a
        // pause after the one before, however many searches run.
        let anime = library.kind == "anime";
        let answers = futures_util::future::join_all(asks.into_iter().map(|(indexer, calls)| {
            let (wanted, names, title) = (&wanted, &names, &title);
            async move {
                let turn = self.indexer_turn(indexer.id).await;
                // Another search may have used the day's calls while this one waited its turn.
                let fresh = self.get(indexer.id).ok();
                let left = match fresh.map(|fresh| self.calls_left(&fresh)) {
                    Some(Ok(left)) if left.is_none_or(|left| left >= calls) => left,
                    None => None,
                    Some(_) => return (indexer, None),
                };
                let meter = meter::Meter::new(left);
                let started = std::time::Instant::now();
                let result = meter.count(self.ask_indexer(&indexer, wanted, names, title, anime, pack_season)).await;
                // Noted before the turn ends, so the next search of this indexer sees the calls.
                let noted = self.note_query(
                    &indexer,
                    meter.calls(),
                    result.is_ok(),
                    result.as_ref().map_or(0, |(list, _)| list.len()),
                    started.elapsed().as_millis(),
                );
                drop(turn);
                if let Err(error) = noted {
                    tracing::warn!(indexer = %indexer.name, %error, "the search could not be noted");
                }
                (indexer, Some((result, meter.limit())))
            }
        }))
        .await;
        for (indexer, result) in answers {
            let Some((result, limit)) = result else {
                tracing::debug!(indexer = %indexer.name, "its calls were used up meanwhile; the indexer is left out");
                asked -= 1;
                left_out += 1;
                continue;
            };
            match result {
                Ok((releases, whole)) => {
                    match limit {
                        // It said so when a part of the answer was there already.
                        Some(why) => self.mark_failure(&indexer, &IndexerError::LimitReached(why))?,
                        None => self.mark_success(&indexer)?,
                    }
                    found += releases.len();
                    let judged = releases
                        .iter()
                        .map(|release| self.judge(item_id, &indexer, release, &wanted, &scoring))
                        .collect::<IndexerResult<Vec<_>>>()?;
                    self.save_judged(&judged)?;
                    if for_each {
                        self.note_served(item_id, indexer.id, whole.for_one(&judged))?;
                        for other in also {
                            let Some(episode) = self.episode_row(*other)? else { continue };
                            let wanted = Target::Episode(decision::WantedEpisode {
                                names: &names,
                                year: title.year,
                                qualities: &profile.qualities,
                                season: episode.season,
                                episode: episode.episode,
                                runtime_minutes: episode.runtime_minutes.or(title.runtime_minutes),
                                absolute: episode
                                    .absolute
                                    .filter(|_| library.kind == "anime" && library.type_settings.absolute_numbers),
                                alt: episode.alt,
                                air_date: episode.air_date.as_deref(),
                            });
                            let mut its = Vec::new();
                            for release in &releases {
                                let judged = self.judge(*other, &indexer, release, &wanted, &scoring)?;
                                // Those of the other episodes are stored with these.
                                if !judged.rejected.as_deref().is_some_and(decision::is_another_episode) {
                                    its.push(judged);
                                }
                            }
                            self.save_judged(&its)?;
                            self.note_served(*other, indexer.id, whole.for_one(&its))?;
                        }
                        continue;
                    }
                    // A pack of the season is the same for each of its episodes.
                    for other in also {
                        let mut packs = Vec::new();
                        for (release, _) in releases.iter().zip(&judged).filter(|(_, j)| j.whole_season) {
                            packs.push(self.judge(*other, &indexer, release, &wanted, &scoring)?);
                        }
                        self.save_judged(&packs)?;
                    }
                }
                Err(error) => self.mark_failure(&indexer, &error)?,
            }
        }

        Ok(Asked { found, asked, left_out, served })
    }

    /// Ask one indexer for what is wanted, in each way it can be asked: a site stops early once it has found
    /// something. Returns what it found, and whether that is all it has of the season.
    async fn ask_indexer(
        &self,
        indexer: &Indexer,
        wanted: &Target<'_>,
        names: &[&str],
        title: &ar_catalog::TitleDetail,
        anime: bool,
        pack_season: Option<SeasonAsk>,
    ) -> IndexerResult<(Vec<newznab::FoundRelease>, season_search::Whole)> {
        let imdb = title.external_ids.get("imdb").map(String::as_str);
        let tvdb = title.external_ids.get("tvdb").map(String::as_str);
        if let (Some(SeasonAsk { number, episodes: Some(episodes) }), Target::Episode(episode)) = (pack_season, wanted)
        {
            return self.search_each_of_season(indexer, episode, names, title, number, anime, episodes).await;
        }
        let result = if let Some(season) = pack_season {
            self.search_season_on(indexer, names, title, season.number, anime).await
        } else if indexer.kind == "definition" {
            self.search_site(indexer, wanted, names, title, anime).await
        } else if indexer.kind == "nyaa" {
            // nyaa.si is searched by words. Each name the title goes by is tried, up to four.
            let (queries, section): (Vec<String>, nyaa::Section) = match &wanted {
                Target::Movie(m) => (
                    names
                        .iter()
                        .take(4)
                        .map(|name| match m.year {
                            Some(year) => format!("{name} {year}"),
                            None => name.to_string(),
                        })
                        .collect(),
                    if anime { nyaa::Section::Anime } else { nyaa::Section::LiveAction },
                ),
                Target::Episode(e) => (
                    // The site finds whole words only, and "S01E05" is one word: an episode is
                    // asked for in each way it is written, under the names that differ from each other.
                    words_to_search(names, 3)
                        .into_iter()
                        .flat_map(|name| {
                            let mut ways = vec![format!("{name} S{:02}E{:02}", e.season, e.episode)];
                            if let Some((season, episode)) = e.alt {
                                ways.push(format!("{name} S{season:02}E{episode:02}"));
                            }
                            if let Some(number) = e.absolute {
                                ways.push(format!("{name} {number:02}"));
                            }
                            ways
                        })
                        .collect(),
                    if anime { nyaa::Section::Anime } else { nyaa::Section::LiveAction },
                ),
                Target::Album(a) => (vec![format!("{} {}", a.artist, a.album)], nyaa::Section::Audio),
            };
            let mut result = nyaa::search(&self.http, &indexer.url, &queries, section).await;
            // Nothing for the exact episode: ask for the title alone, which brings its newest
            // releases however they are numbered. Each is judged as any other.
            if matches!(&result, Ok(list) if list.is_empty()) && matches!(wanted, Target::Episode(_)) {
                let wider: Vec<String> = words_to_search(names, 2).into_iter().map(str::to_string).collect();
                result = nyaa::search(&self.http, &indexer.url, &wider, section).await;
            }
            result
        } else {
            match &wanted {
                Target::Movie(_) => {
                    newznab::search_movie(
                        &self.http,
                        &indexer.url,
                        &indexer.api_key,
                        MOVIE_CATEGORIES,
                        imdb,
                        &title.name,
                        title.year,
                    )
                    .await
                }
                Target::Episode(e) => {
                    let mut found = newznab::search_episode(
                        &self.http,
                        &indexer.url,
                        &indexer.api_key,
                        TV_CATEGORIES,
                        tvdb,
                        &title.name,
                        e.season,
                        e.episode,
                    )
                    .await;
                    // A show with an episode on most days is posted by its day: ask for that too.
                    if let (Ok(list), Some(day)) =
                        (&mut found, e.air_date.filter(|_| e.episode > 60 || e.season > 1900))
                        && let Ok(more) = newznab::search_by_name(
                            &self.http,
                            &indexer.url,
                            &indexer.api_key,
                            TV_CATEGORIES,
                            &format!("{} {}", title.name, day.replace('-', " ")),
                        )
                        .await
                    {
                        list.extend(more);
                    }
                    // Anime is posted under "Title - 30": ask by name and count as well.
                    if let (Ok(list), Some(number)) = (&mut found, e.absolute) {
                        // The name in the catalogue and up to three other names that differ and
                        // are in Latin letters: anime is mostly posted under its Japanese name
                        // written that way, and a name in another script finds nothing.
                        for name in words_to_search(names, 4) {
                            let query = format!("{name} {number:02}");
                            if let Ok(more) = newznab::search_by_name(
                                &self.http,
                                &indexer.url,
                                &indexer.api_key,
                                ANIME_CATEGORIES,
                                &query,
                            )
                            .await
                            {
                                list.extend(more);
                            }
                        }
                    }
                    // Nothing for the exact episode: ask for the title alone.
                    if let Ok(list) = &mut found
                        && list.is_empty()
                        && let Ok(more) = newznab::search_by_name(
                            &self.http,
                            &indexer.url,
                            &indexer.api_key,
                            TV_CATEGORIES,
                            &title.name,
                        )
                        .await
                    {
                        list.extend(more);
                    }
                    found
                }
                Target::Album(a) => {
                    newznab::search_album(
                        &self.http,
                        &indexer.url,
                        &indexer.api_key,
                        MUSIC_CATEGORIES,
                        a.artist,
                        a.album,
                    )
                    .await
                }
            }
        };
        result.map(|list| (list, season_search::Whole::No))
    }

    /// Wait for this indexer's turn: one search at a time on each indexer, and at least
    /// `INDEXER_PAUSE` after the one before. Hold the returned guard while asking it.
    async fn indexer_turn(&self, indexer_id: i64) -> tokio::sync::OwnedMutexGuard<Option<std::time::Instant>> {
        let lane = {
            let mut turns = self.turns.lock().unwrap_or_else(|p| p.into_inner());
            turns.entry(indexer_id).or_default().clone()
        };
        let mut guard = lane.lock_owned().await;
        if let Some(last) = *guard {
            let since = last.elapsed();
            if since < INDEXER_PAUSE {
                tokio::time::sleep(INDEXER_PAUSE - since).await;
            }
        }
        *guard = Some(std::time::Instant::now());
        guard
    }

    /// Ask one indexer for a whole season: by season number where it can, and by words.
    async fn search_season_on(
        &self,
        indexer: &Indexer,
        names: &[&str],
        title: &ar_catalog::TitleDetail,
        season: i64,
        anime: bool,
    ) -> IndexerResult<Vec<newznab::FoundRelease>> {
        match indexer.kind.as_str() {
            "newznab" | "torznab" => {
                let tvdb = title.external_ids.get("tvdb").map(String::as_str);
                newznab::search_season(
                    &self.http,
                    &indexer.url,
                    &indexer.api_key,
                    TV_CATEGORIES,
                    tvdb,
                    &title.name,
                    season,
                )
                .await
            }
            "nyaa" => {
                let queries = season_words(names, season, anime);
                let section = if anime { nyaa::Section::Anime } else { nyaa::Section::LiveAction };
                nyaa::search(&self.http, &indexer.url, &queries, section).await
            }
            _ => {
                let definition = self.definition_of(indexer)?;
                let mut found: Vec<newznab::FoundRelease> = Vec::new();
                for (index, name) in words_to_search(names, 2).into_iter().enumerate() {
                    if index > 0 {
                        tokio::time::sleep(std::time::Duration::from_secs_f64(
                            definition.request_delay.clamp(1.0, 10.0),
                        ))
                        .await;
                    }
                    let query = ar_cardigann::Query {
                        keywords: format!("{name} S{season:02}"),
                        season: Some(season),
                        kind: "tv".into(),
                        tvdb_id: title.external_ids.get("tvdb").cloned(),
                        imdb_id: title.external_ids.get("imdb").cloned(),
                        ..Default::default()
                    };
                    season_search::add(&mut found, self.ask_site(indexer, &definition, &query).await?);
                }
                Ok(found)
            }
        }
    }

    /// Search a site through its definition: a movie by each name of the title, up to three; an
    /// episode by each name that differs, in each way the episode is written.
    async fn search_site(
        &self,
        indexer: &Indexer,
        wanted: &Target<'_>,
        names: &[&str],
        title: &ar_catalog::TitleDetail,
        anime: bool,
    ) -> IndexerResult<Vec<newznab::FoundRelease>> {
        let definition = self.definition_of(indexer)?;
        let id = |source: &str| title.external_ids.get(source).cloned();
        let tv = |keywords: String, numbered: Option<(i64, i64)>| ar_cardigann::Query {
            keywords,
            season: numbered.map(|(season, _)| season),
            episode: numbered.map(|(_, episode)| episode),
            kind: "tv".into(),
            imdb_id: numbered.and_then(|_| id("imdb")),
            tvdb_id: numbered.and_then(|_| id("tvdb")),
            ..Default::default()
        };
        let mut queries: Vec<ar_cardigann::Query> = Vec::new();
        match wanted {
            Target::Movie(m) => {
                for name in names.iter().take(3) {
                    queries.push(ar_cardigann::Query {
                        keywords: name.to_string(),
                        year: m.year,
                        kind: "movie".into(),
                        imdb_id: id("imdb"),
                        tmdb_id: id("tmdb_movie"),
                        ..Default::default()
                    });
                }
            }
            // Each name that differs, in each way the episode is written.
            Target::Episode(e) => {
                for ask in site_asks_for_episode(names, e, anime) {
                    queries.push(match ask {
                        SiteAsk::Count(name, count) => tv(format!("{name} {count:02}"), None),
                        SiteAsk::Numbered(name, season, episode) => tv(name.to_string(), Some((season, episode))),
                    });
                }
            }
            Target::Album(a) => queries.push(ar_cardigann::Query {
                keywords: format!("{} {}", a.artist, a.album),
                artist: Some(a.artist.to_string()),
                album: Some(a.album.to_string()),
                kind: "music".into(),
                ..Default::default()
            }),
        }
        // Nothing for the exact episode: the title alone brings its newest releases however they
        // are numbered. Each is judged as any other.
        let wider: Vec<ar_cardigann::Query> = match wanted {
            Target::Episode(_) => {
                words_to_search(names, 2).into_iter().map(|name| tv(name.to_string(), None)).collect()
            }
            _ => Vec::new(),
        };
        let mut found: Vec<newznab::FoundRelease> = Vec::new();
        let exact = queries.len();
        for (index, query) in queries.iter().chain(&wider).enumerate() {
            if index >= exact && !found.is_empty() {
                break;
            }
            if index > 0 {
                tokio::time::sleep(std::time::Duration::from_secs_f64(definition.request_delay.clamp(1.0, 10.0))).await;
            }
            season_search::add(&mut found, self.ask_site(indexer, &definition, query).await?);
        }
        Ok(found)
    }

    /// Judge a release for an item: what it is, whether it may be taken and how good it is.
    /// Nothing is written: see [`Self::save_judged`].
    fn judge(
        &self,
        item_id: i64,
        indexer: &Indexer,
        release: &newznab::FoundRelease,
        wanted: &Target,
        scoring: &Scoring,
    ) -> IndexerResult<JudgedRelease> {
        let rests = scoring.resting.why(&release.guid, &release.download_url, &release.title);
        let by_rule: Option<String> = self
            .db
            .read()?
            .query_row(
                "SELECT reason FROM blocklist WHERE item_id = ?1 AND rule_key = ?2",
                params![item_id, name_key(&release.title)],
                |r| r.get(0),
            )
            .optional()?;
        let mut whole_season = false;
        let refused_pack = scoring.packs_refused.filter(|_| is_pack(&release.title));
        // Said last, when nothing else speaks against it.
        let brings_little = refused_pack == Some(PACK_BRINGS_LITTLE);
        let refused_pack = refused_pack.filter(|_| !brings_little);
        let mut verdict = match wanted {
            Target::Movie(movie) => decision::evaluate(&release.title, release.size_bytes, movie),
            // A pack of a season that has aired is judged as the season, per episode.
            Target::Episode(_)
                if let Some(season) = &scoring.season
                    && is_pack(&release.title) =>
            {
                let as_season = decision::evaluate_season(&release.title, release.size_bytes, season);
                // A release of a few episodes is not the season: it is judged as before.
                if as_season.rejected.as_deref() == Some("It is not a pack of a whole season") {
                    let Target::Episode(episode) = wanted else { unreachable!() };
                    decision::evaluate_episode(&release.title, release.size_bytes, episode)
                } else {
                    whole_season = as_season.rejected.is_none();
                    as_season
                }
            }
            Target::Episode(episode) => decision::evaluate_episode(&release.title, release.size_bytes, episode),
            Target::Album(album) => decision::evaluate_album(&release.title, release.size_bytes, album),
        };
        let music_quality = matches!(wanted, Target::Album(_)).then(|| decision::music_quality(&release.title));
        if let Some(why) = refused_pack
            && verdict.rejected.is_none()
        {
            verdict.rejected = Some(why.into());
        } else if let Some(reason) = by_rule {
            verdict.rejected = Some(format!("{BLOCKED_BY_RULE}{reason}"));
        } else if let Some(why) = rests {
            verdict.rejected = Some(why);
        }
        if verdict.rejected.is_none() && release.passworded {
            verdict.rejected = Some("The indexer says it needs a password".into());
        }
        let protocol = if indexer.kind == "newznab" { "usenet" } else { "torrent" };
        if protocol == "torrent" {
            // A torrent nobody seeds cannot be downloaded.
            if verdict.rejected.is_none() && release.seeders == Some(0) {
                verdict.rejected = Some("It has no seeders".into());
            }
            if verdict.rejected.is_none()
                && let (Some(least), Some(seeders)) = (indexer.min_seeders, release.seeders)
                && seeders < least
            {
                verdict.rejected = Some(format!("It has {seeders} seeders and this indexer needs {least}"));
            }
            // Usenet first: at the same quality the Usenet release is taken, also over a torrent proper.
            verdict.score -= TORRENT_PENALTY;
            // Between two torrents that are otherwise alike, the one that costs no ratio is taken.
            if release.freeleech {
                verdict.score += FREELEECH_BONUS;
            }
            // More seeders is a faster and surer download: between torrents that are otherwise
            // alike, the one with more of them is taken.
            verdict.score += seeder_bonus(release.seeders);
        }
        if verdict.rejected.is_none() && scoring.both_sounds && night::only_dubbed(&release.title) {
            verdict.rejected =
                Some("It says that it is dubbed, and the library requires the original sound too".into());
        }
        if verdict.rejected.is_none()
            && let Some(entry) = preferences::missing(&scoring.required, &release.title, &scoring.dubs)
        {
            verdict.rejected = Some(format!("It does not have “{entry}”, which is required"));
        }
        if verdict.rejected.is_none()
            && let Some(entry) = scoring.forbidden.iter().find(|entry| preferences::matches(entry, &release.title))
        {
            verdict.rejected = Some(format!("It has “{entry}”, which is not wanted"));
        }
        if verdict.rejected.is_none()
            && let Some(taken) = &scoring.languages
            && let Some(parsed) = &verdict.parsed
            && let Some(code) = ar_parser::language::unwanted_language(
                &ar_parser::language::spoken(&release.title, Some(&parsed.title)),
                taken,
            )
        {
            verdict.rejected = Some(format!(
                "It is in {}, which is not the title's language or one you take",
                ar_parser::language::language_name(code)
            ));
        }
        // A pack holds many episodes, so the limit for one does not say anything about it.
        if verdict.rejected.is_none()
            && scoring.max_bytes > 0
            && release.size_bytes > scoring.max_bytes
            && !is_pack(&release.title)
        {
            verdict.rejected = Some(format!(
                "It is {} GB and the limit is {} GB",
                release.size_bytes / 1_073_741_824,
                scoring.max_bytes / 1_073_741_824
            ));
        }
        // Custom formats: add up the scores of those that match, and hold the profile's minimum.
        let matched: Vec<&formats::Compiled> = scoring
            .formats
            .iter()
            .filter(|f| f.matches(&release.title, verdict.parsed.as_ref(), release.size_bytes))
            .collect();
        let format_score: i64 = matched
            .iter()
            .map(|f| scoring.scores.get(&f.id).copied().unwrap_or(0))
            .sum::<i64>()
            .clamp(-900_000, 900_000);
        let format_names: Vec<&str> = matched.iter().map(|f| f.name.as_str()).collect();
        if verdict.rejected.is_none() && format_score < scoring.min_score {
            verdict.rejected = Some(format!(
                "Its custom format score {format_score} is below the profile's minimum {}",
                scoring.min_score
            ));
        }
        let for_dub = match &scoring.dub_season {
            Some(season) if brings_little && whole_season && verdict.rejected.is_none() => {
                self.is_dub_pack(season, &release.title, release.size_bytes, protocol)?
            }
            _ => false,
        };
        if verdict.rejected.is_none() && brings_little && !for_dub {
            verdict.rejected = Some(PACK_BRINGS_LITTLE.into());
        }
        let parsed = verdict.parsed.as_ref();
        let group = preferences::group_of(&release.title, parsed.and_then(|p| p.release_group.as_deref()));
        let season_group = scoring.season_group.as_deref();
        let (_, mut preferred) =
            preferences::score(&scoring.preferences, season_group, &release.title, group.as_deref(), &scoring.dubs);
        let (beside, quality) = (scoring.beside.get(&item_id), parsed.map(|p| p.quality).or(music_quality));
        let is_album = matches!(wanted, Target::Album(_));
        let behind = beside.filter(|_| !is_album).map_or_else(codec::Behind::default, |beside| {
            let bytes = match &scoring.season {
                Some(season) if whole_season => Some(release.size_bytes / season.episodes.max(1)),
                _ if is_pack(&release.title) => None,
                _ => Some(release.size_bytes),
            };
            beside.behind(&release.title, quality, bytes)
        });
        let preference = codec::liking(
            &scoring.preferences,
            season_group,
            &release.title,
            group.as_deref(),
            is_album || beside.is_some_and(|beside| beside.av1_is_asked_for),
            &scoring.dubs,
        );
        // A pack of a season still airing comes after every single episode (it is partial or
        // fake). A whole pack of an aired season comes first at its quality.
        if whole_season {
            preferred.insert(0, preferences::WHOLE_SEASON.to_string());
        }
        // Quality decides first, then what the library prefers, then the rest.
        let score = preferences::final_score(
            verdict.score,
            preference,
            preferences::indexer_rank(scoring.indexers, indexer.id)
                + if protocol == "usenet" { preferences::USENET_RANK } else { 0 },
            format_score,
        )
        + if whole_season && verdict.rejected.is_none() { preferences::PACK_FIRST } else { 0 }
        - behind.places() * preferences::PLACE_BEHIND
        - if behind.small {
            preferences::MUCH_SMALLER
        } else if protocol == "torrent" && has_few_seeders(release.seeders) {
            preferences::LIKELY_TO_FAIL
        } else {
            0
        }
        // The last word between releases that are equal in everything else: the exact count.
        + release.seeders.unwrap_or(0).clamp(0, 500);
        Ok(JudgedRelease {
            item_id,
            indexer_id: indexer.id,
            release: release.clone(),
            quality,
            group,
            score,
            rejected: verdict.rejected,
            format_score,
            formats: serde_json::to_string(&format_names).unwrap_or_else(|_| "[]".into()),
            protocol,
            preferred: serde_json::to_string(&preferred).unwrap_or_else(|_| "[]".into()),
            whole_season,
        })
    }

    /// Store judged releases, a few in each write, so the writer is taken a few times for a
    /// search and never for long. A release seen before keeps its grabbed mark; its verdict is
    /// brought up to date.
    fn save_judged(&self, judged: &[JudgedRelease]) -> IndexerResult<()> {
        for batch in judged.chunks(SAVE_BATCH) {
            // What is there of them is read before the writer is taken: on a busy disk each page that is not in memory takes
            // its time, and the write finds them there.
            {
                let conn = self.db.read()?;
                let mut there =
                    conn.prepare_cached("SELECT length(formats) FROM release WHERE item_id = ?1 AND guid = ?2")?;
                for one in batch {
                    there.query_row(params![one.item_id, one.release.guid], |r| r.get::<_, i64>(0)).optional()?;
                }
            }
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            {
                let mut insert = tx.prepare_cached(
                    "INSERT INTO release (item_id, indexer_id, protocol, title, guid, download_url, size_bytes, published_at,
                                          quality, release_group, score, rejected_reason, found_at, format_score, formats, seeders,
                                          preferred, info_url, freeleech)
                     VALUES (?1, ?2, ?15, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?16, ?17, ?18, ?19)
                     ON CONFLICT(item_id, guid) DO UPDATE SET
                         download_url = excluded.download_url, score = excluded.score, seeders = excluded.seeders,
                         info_url = excluded.info_url, freeleech = excluded.freeleech,
                         rejected_reason = excluded.rejected_reason, found_at = excluded.found_at,
                         format_score = excluded.format_score, formats = excluded.formats,
                         quality = excluded.quality, release_group = excluded.release_group,
                         preferred = excluded.preferred",
                )?;
                for one in batch {
                    let release = &one.release;
                    insert.execute(params![
                        one.item_id,
                        one.indexer_id,
                        release.title,
                        release.guid,
                        release.download_url,
                        release.size_bytes,
                        release.published_at,
                        one.quality,
                        one.group,
                        one.score,
                        one.rejected,
                        now(),
                        one.format_score,
                        one.formats,
                        one.protocol,
                        release.seeders,
                        one.preferred,
                        release.info_url,
                        release.freeleech
                    ])?;
                }
            }
            tx.commit()?;
        }
        Ok(())
    }

    /// Wait for a download of the same series that is under way and holds this episode: a
    /// season pack, or a release of several episodes. Nothing is searched for then.
    /// Whether the item has a download on its way: one of its own that is not an upgrade, or the
    /// season pack it waits for. No second automatic download is started for such an item,
    /// whatever its state says: a wrong state once cost hundreds of gigabytes of downloads that
    /// were thrown away.
    pub fn has_download_on_its_way(&self, item_id: i64) -> IndexerResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM download WHERE item_id = ?1 AND is_upgrade = 0
                              AND state NOT IN ('imported', 'failed', 'cancelled'))
                 OR EXISTS(SELECT 1 FROM item i JOIN download d ON d.id = i.pack_download_id
                            WHERE i.id = ?1 AND d.state NOT IN ('imported', 'failed', 'cancelled'))",
            [item_id],
            |r| r.get(0),
        )?)
    }

    fn join_running_pack(&self, item_id: i64) -> IndexerResult<Option<SearchOutcome>> {
        if self.has_download_on_its_way(item_id)? {
            return Ok(Some(SearchOutcome::NotWanted));
        }
        type EpisodeRow = (i64, i64, i64, Option<i64>, Option<i64>);
        let episode: Option<EpisodeRow> = self
            .db
            .read()?
            .query_row(
                "SELECT title_id, season_number, episode_number, alt_season, alt_episode FROM item
                  WHERE id = ?1 AND kind = 'episode' AND season_number IS NOT NULL AND episode_number IS NOT NULL",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((title_id, season, number, alt_season, alt_episode)) = episode else { return Ok(None) };
        let running: Vec<(i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT d.id, d.name FROM download d JOIN item i ON i.id = d.item_id
                  WHERE i.title_id = ?1 AND d.item_id != ?2
                    AND (d.is_upgrade = 0 OR EXISTS (SELECT 1 FROM pack_item p WHERE p.download_id = d.id))
                    AND d.state NOT IN ('imported', 'failed', 'cancelled') ORDER BY d.id",
            )?;
            stmt.query_map(params![title_id, item_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let target_season = alt_season.unwrap_or(season);
        let target_number = alt_episode.unwrap_or(number);
        let holds = |name: &str| {
            ar_parser::parse_episode(name).is_some_and(|parsed| {
                let s = i64::from(parsed.season);
                let matches_target = s == target_season
                    && (parsed.full_season
                        || (parsed.episodes.len() > 1
                            && parsed.episodes.iter().any(|e| i64::from(*e) == target_number)));
                let matches_main = s == season
                    && (parsed.full_season
                        || (parsed.episodes.len() > 1 && parsed.episodes.iter().any(|e| i64::from(*e) == number)));
                matches_target || matches_main
            })
        };
        let Some((download_id, release_title)) = running.into_iter().find(|(_, name)| holds(name)) else {
            return Ok(None);
        };
        if self.lifecycle.item_state(item_id)? == ItemState::Unavailable {
            self.lifecycle.transition(item_id, ItemState::Wanted, None)?;
        }
        self.db
            .write()
            .execute("UPDATE item SET pack_download_id = ?1 WHERE id = ?2", params![download_id, item_id])?;
        self.lifecycle.transition(
            item_id,
            ItemState::Downloading,
            Some("It comes with a release that is already downloading for another episode."),
        )?;
        Ok(Some(SearchOutcome::Grabbed { download_id, release_title, why: None }))
    }

    /// Tie every episode of the title that waits for a release and that the pack holds to the
    /// pack's download. They wait for it and get no download of their own. Returns how many.
    pub fn tie_pack(&self, download_id: i64, item_id: i64, release_title: &str) -> IndexerResult<usize> {
        let Some(info) = self.season_info(item_id)? else { return Ok(0) };
        let release_title = release_title.split('|').next().unwrap_or(release_title);
        // A name of the series that stands for a later season ("Made Up Show II S01") is that season.
        let title = self.catalog.title(info.title_id)?;
        let mut names = vec![title.name.as_str()];
        names.extend(title.original_name.as_deref());
        names.extend(title.aliases.iter().map(String::as_str));
        let series = ar_parser::parse_episode(release_title)
            .map(|p| p.release.title)
            .or_else(|| ar_parser::parse_anime(release_title).map(|p| p.title))
            .unwrap_or_default();
        let named = ar_parser::season_named(&series, &names).map(i64::from);
        let in_season = |own: i64| match named {
            Some(named) if own <= 1 => named,
            _ => own,
        };
        // What the pack holds, in the numbering releases use: (season, episode, count from the first).
        let holds: Box<dyn Fn(i64, i64, Option<i64>) -> bool> =
            if let Some((seasons, _)) = decision::pack_seasons(release_title) {
                let seasons = match seasons {
                    decision::PackSeasons::One(own) => decision::PackSeasons::One(in_season(own)),
                    other => other,
                };
                Box::new(move |season, _, _| seasons.holds(season))
            } else if let Some(parsed) = ar_parser::parse_episode(release_title).filter(|p| p.episodes.len() > 1) {
                let own = in_season(i64::from(parsed.season));
                Box::new(move |season, episode, _| {
                    season == own && parsed.episodes.iter().any(|e| i64::from(*e) == episode)
                })
            } else if let Some(parsed) = ar_parser::parse_anime(release_title).filter(|p| p.episodes.len() > 1) {
                let own = parsed.season.map(i64::from).map(in_season).or(named);
                Box::new(move |season, episode, absolute| match own {
                    Some(own) => season == own && parsed.episodes.iter().any(|e| i64::from(*e) == episode),
                    None => absolute.is_some_and(|n| parsed.episodes.iter().any(|e| i64::from(*e) == n)),
                })
            } else {
                return Ok(0);
            };
        // (id, season and episode as releases number them, count from the first)
        type Waiting = (i64, Option<i64>, Option<i64>, Option<i64>);
        let waiting: Vec<Waiting> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id,
                        coalesce(alt_season, season_number),
                        coalesce(alt_episode, episode_number),
                        absolute_number
                   FROM item
                  WHERE title_id = ?1 AND id != ?2 AND kind = 'episode' AND state IN ('wanted', 'unavailable')
                    AND id NOT IN (SELECT item_id FROM hands_off)",
            )?;
            stmt.query_map(params![info.title_id, item_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut tied = 0;
        for (id, season, episode, absolute) in waiting {
            let (Some(season), Some(episode)) = (season, episode) else { continue };
            if !holds(season, episode, absolute) || self.has_download_on_its_way(id)? {
                continue;
            }
            if self.lifecycle.item_state(id)? == ItemState::Unavailable {
                self.lifecycle.transition(id, ItemState::Wanted, None)?;
            }
            self.db.write().execute("UPDATE item SET pack_download_id = ?1 WHERE id = ?2", params![download_id, id])?;
            self.lifecycle.transition(
                id,
                ItemState::Downloading,
                Some("It comes with the season pack that is downloading."),
            )?;
            tied += 1;
        }
        tracing::info!(
            download = download_id,
            title = info.title_id,
            tied,
            release = release_title,
            "episodes tied to the season pack"
        );
        Ok(tied)
    }

    /// Why no season pack is taken for this episode, or `None` when one may be. A pack is taken
    /// when the season has no file yet (it is being started), or when at least three of its
    /// episodes, or half of them, are wanted. One or two missing episodes of a season that is
    /// otherwise on disk are searched for on their own: a pack would bring little else, and
    /// packs often lack such an episode (a late one-off, or one the releases number apart).
    /// After a pack did not hold the episode, none is taken for it again.
    pub fn packs_refused(&self, item_id: i64) -> IndexerResult<Option<&'static str>> {
        if self.packs_did_not_hold(item_id)? {
            return Ok(Some("A season pack did not hold this episode before; it is searched for on its own"));
        }
        let Some(info) = self.season_info(item_id)? else { return Ok(None) };
        let (wanted, on_disk): (i64, i64) = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT state IN ('wanted', 'unavailable'), state IN ('on_disk', 'watched') FROM item WHERE id = ?1",
            )?;
            let mut counts = (0, 0);
            for id in &info.episodes {
                let (is_wanted, has_file): (bool, bool) = stmt.query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                counts.0 += i64::from(is_wanted);
                counts.1 += i64::from(has_file);
            }
            counts
        };
        let episodes = info.episodes.len() as i64;
        let pays = on_disk == 0 || wanted >= 3 || wanted * 2 >= episodes;
        Ok((!pays).then_some(PACK_BRINGS_LITTLE))
    }

    /// Whether a season pack was taken for this item before and held no file for it.
    fn packs_did_not_hold(&self, item_id: i64) -> IndexerResult<bool> {
        let refused: Option<i64> = self
            .db
            .read()?
            .query_row("SELECT packs_refused_at FROM item WHERE id = ?1", [item_id], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(refused.is_some())
    }

    /// A season pack was taken for this item and held no file for it: from now on it is searched
    /// for as a single episode, and the packs already found for it are not taken.
    pub fn refuse_packs(&self, item_id: i64) -> IndexerResult<()> {
        self.db.write().execute("UPDATE item SET packs_refused_at = ?1 WHERE id = ?2", params![now(), item_id])?;
        let found: Vec<(i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt =
                conn.prepare("SELECT id, title FROM release WHERE item_id = ?1 AND rejected_reason IS NULL")?;
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        for (id, _) in found.into_iter().filter(|(_, title)| is_pack(title)) {
            self.db.write().execute(
                "UPDATE release SET rejected_reason = ?1 WHERE id = ?2",
                params!["A season pack did not hold this episode before; it is searched for on its own", id],
            )?;
        }
        Ok(())
    }

    /// The same for the item a download was for.
    pub fn refuse_packs_for_download(&self, download_id: i64) -> IndexerResult<()> {
        let item_id: i64 =
            self.db.read()?.query_row("SELECT item_id FROM download WHERE id = ?1", [download_id], |r| r.get(0))?;
        self.refuse_packs(item_id)
    }

    /// When an item may be grabbed for again after two of its downloads failed within an hour:
    /// `Some(time)` while that wait runs. A loop of any cause then costs two downloads at most.
    pub fn grabs_paused_until(&self, item_id: i64) -> IndexerResult<Option<i64>> {
        let (count, last): (i64, Option<i64>) = self.db.read()?.query_row(
            "SELECT count(*), max(finished_at) FROM download
              WHERE item_id = ?1 AND state = 'failed' AND finished_at > ?2",
            params![item_id, now() - 3600],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(last
            .filter(|_| count >= FAILURES_BEFORE_PAUSE)
            .map(|last| last + GRAB_PAUSE_SECS)
            .filter(|until| *until > now()))
    }

    /// Hold an item whose grabs are paused: it is unavailable with the reason, and searched for
    /// again when the pause ends.
    fn hold_for_pause(&self, item_id: i64, until: i64, attempt: usize) -> IndexerResult<SearchOutcome> {
        let hours = ((until - now()) as f64 / 3600.0).ceil().max(1.0) as i64;
        let detail = format!(
            "Two downloads failed within an hour; nothing is grabbed for it for {hours} {}. Search now goes ahead anyway.",
            if hours == 1 { "hour" } else { "hours" }
        );
        tracing::warn!(item = item_id, until, "two downloads of an item failed within an hour; its grabs are paused");
        if self.lifecycle.item_state(item_id)? == ItemState::Downloading {
            self.lifecycle.transition(item_id, ItemState::Wanted, None)?;
        }
        // An item that was unavailable already gets the reason too: it said why no release was
        // allowed before, and now says that its grabs are paused and for how long.
        if matches!(self.lifecycle.item_state(item_id)?, ItemState::Wanted | ItemState::Unavailable) {
            self.lifecycle.transition(item_id, ItemState::Unavailable, Some(&detail))?;
        }
        self.jobs.enqueue_at(JOB_SEARCH_ITEM, json!({"itemId": item_id, "attempt": attempt}), 0, until)?;
        Ok(SearchOutcome::NothingFound { found: 0, retry_in_secs: until - now() })
    }

    /// Whether this search of an episode looks for its season as one pack. Only one search of a
    /// season does at a time, and a season is searched for so at most once a day.
    fn claim_season_search(&self, item_id: i64) -> IndexerResult<SeasonTurn> {
        let Some(info) = self.season_info(item_id)? else { return Ok(SeasonTurn::Skip) };
        if !info.fully_aired || (self.packs_refused(item_id)?.is_some() && self.dub_season(item_id)?.is_none()) {
            return Ok(SeasonTurn::Skip);
        }
        let at = now();
        let claimed = self.db.write().execute(
            "INSERT INTO season_search (title_id, season, searched_at, done_at) VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(title_id, season) DO UPDATE SET searched_at = excluded.searched_at, done_at = NULL
              WHERE season_search.searched_at <= ?3 - ?4",
            params![info.title_id, info.season, at, SEASON_SEARCH_EVERY_SECS],
        )?;
        if claimed == 1 {
            tracing::info!(
                title = info.title_id,
                season = info.season,
                item = item_id,
                "searching the season as one pack"
            );
            return Ok(SeasonTurn::Search(info));
        }
        let (searched_at, done_at): (i64, Option<i64>) = self.db.read()?.query_row(
            "SELECT searched_at, done_at FROM season_search WHERE title_id = ?1 AND season = ?2",
            params![info.title_id, info.season],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(if done_at.is_none() && searched_at > at - SEASON_SEARCH_WAIT_SECS {
            SeasonTurn::Wait
        } else {
            SeasonTurn::Skip
        })
    }

    fn season_search_done(&self, info: &SeasonInfo) -> IndexerResult<()> {
        self.db.write().execute(
            "UPDATE season_search SET done_at = ?3 WHERE title_id = ?1 AND season = ?2",
            params![info.title_id, info.season, now()],
        )?;
        Ok(())
    }

    /// The item's season in the numbering releases use: its episodes, whether all of them have
    /// aired, and what else of the series is waited for. `None` for a movie, an album, or a special.
    pub fn season_info(&self, item_id: i64) -> IndexerResult<Option<SeasonInfo>> {
        let me: Option<(i64, Option<i64>, Option<i64>)> = self
            .db
            .read()?
            .query_row(
                "SELECT title_id, season_number, alt_season FROM item WHERE id = ?1 AND kind = 'episode'",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((title_id, Some(tmdb_season), alt_season)) = me else { return Ok(None) };
        // (id, season as releases number it, air date, state)
        let episodes: Vec<(i64, i64, Option<String>, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id, coalesce(alt_season, season_number), air_date, state FROM item
                  WHERE title_id = ?1 AND kind = 'episode' AND season_number > 0",
            )?;
            stmt.query_map([title_id], |r| {
                Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0), r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        let season = alt_season.unwrap_or(tmdb_season);
        if season <= 0 {
            return Ok(None);
        }
        let today = ar_catalog::today();
        let members: Vec<&(i64, i64, Option<String>, String)> = episodes.iter().filter(|e| e.1 == season).collect();
        let fully_aired =
            members.len() >= 2 && members.iter().all(|e| e.2.as_deref().is_some_and(|day| *day <= *today));
        let mut waited: Vec<i64> = episodes
            .iter()
            .filter(|e| e.1 > 0 && matches!(e.3.as_str(), "wanted" | "unavailable"))
            .map(|e| e.1)
            .collect();
        waited.sort_unstable();
        waited.dedup();
        Ok(Some(SeasonInfo {
            title_id,
            season,
            episodes: members.iter().map(|e| e.0).collect(),
            fully_aired,
            seasons_wanted: waited.len(),
            series_episodes: episodes.len() as i64,
        }))
    }

    /// The release group the item's season started with: the group of the file of the earliest
    /// other episode of the season that has, or had, a file. `None` for a movie or a first episode.
    pub fn season_group(&self, item_id: i64) -> IndexerResult<Option<String>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT f.release_name, coalesce(f.release_group, f.anidb_group)
               FROM item me
               JOIN item other ON other.title_id = me.title_id AND other.id != me.id AND other.kind = 'episode'
                              AND other.season_number IS me.season_number
               JOIN media_file f ON f.item_id = other.id
              WHERE me.id = ?1 AND me.kind = 'episode'
              ORDER BY other.episode_number, f.id DESC",
        )?;
        let files: Vec<(Option<String>, Option<String>)> =
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(files
            .iter()
            .find_map(|(name, group)| preferences::group_of(name.as_deref().unwrap_or(""), group.as_deref())))
    }

    /// Grab the best stored release that is allowed and was not tried before.
    /// Returns `None` when there is none.
    pub fn grab_best(&self, item_id: i64) -> IndexerResult<Option<SearchOutcome>> {
        let dub_season = self.dub_season(item_id)?;
        // A pack that would bring little but the dub was allowed for that alone. What was true then may not be now.
        let only_for_dub = self.packs_refused(item_id)? == Some(PACK_BRINGS_LITTLE);
        let mut best = None;
        let releases = self.releases(item_id)?;
        for r in releases.into_iter().filter(|r| r.rejected_reason.is_none() && r.grabbed_at.is_none()) {
            let Release { id, title, size_bytes: size, protocol, preferred, .. } = r;
            let whole_season = preferred.iter().any(|p| p == preferences::WHOLE_SEASON);
            let for_dub = match &dub_season {
                Some(season) if whole_season && is_pack(&title) => self.is_dub_pack(season, &title, size, &protocol)?,
                _ => false,
            };
            if for_dub || !(only_for_dub && whole_season && self.lacks_dub.get().is_some() && says_two_sounds(&title)) {
                best = Some((id, title, size, for_dub));
                break;
            }
        }
        let Some((release_id, release_title, size, for_dub)) = best else { return Ok(None) };

        // The search took time, and the item may have got a download or a file meanwhile.
        // A second download would then have no use and nothing to run it.
        if self.has_download_on_its_way(item_id)? {
            return Ok(Some(SearchOutcome::NotWanted));
        }
        match self.lifecycle.item_state(item_id)? {
            ItemState::Wanted => {}
            // An unavailable item is wanted again before it can start downloading.
            ItemState::Unavailable => self.lifecycle.transition(item_id, ItemState::Wanted, None)?,
            _ => return Ok(Some(SearchOutcome::NotWanted)),
        }
        // The same release may already be on its way for another episode: a season pack that
        // two wanted episodes both chose. This episode then waits for that download.
        let running: Option<i64> = self
            .db
            .read()?
            .query_row(
                "SELECT d.id FROM download d
                   JOIN release theirs ON theirs.id = d.release_id
                   JOIN release mine ON mine.guid = theirs.guid AND mine.id = ?1
                   JOIN item their_item ON their_item.id = d.item_id
                   JOIN item my_item ON my_item.id = mine.item_id
                  WHERE d.item_id != mine.item_id AND their_item.title_id = my_item.title_id
                    AND d.state NOT IN ('imported', 'failed', 'cancelled')
                  ORDER BY d.id LIMIT 1",
                [release_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(download_id) = running {
            self.db.write().execute("UPDATE release SET grabbed_at = ?1 WHERE id = ?2", params![now(), release_id])?;
            self.db
                .write()
                .execute("UPDATE item SET pack_download_id = ?1 WHERE id = ?2", params![download_id, item_id])?;
            self.lifecycle.transition(
                item_id,
                ItemState::Downloading,
                Some("It comes with a release that is already downloading for another episode."),
            )?;
            return Ok(Some(SearchOutcome::Grabbed { download_id, release_title, why: None }));
        }
        // It also brings the dub for episodes that are there: a download for those, which this one waits for.
        if for_dub && let Some(season) = &dub_season {
            let outcome = self.take_dub_pack(item_id, release_id, &release_title, season, None)?;
            if let SearchOutcome::Grabbed { download_id, .. } = &outcome
                && self.lifecycle.item_state(item_id)? != ItemState::Downloading
            {
                let sql = "UPDATE item SET pack_download_id = ?1 WHERE id = ?2";
                self.db.write().execute(sql, params![download_id, item_id])?;
                self.lifecycle.transition(item_id, ItemState::Downloading, None)?;
            }
            return Ok(Some(outcome));
        }
        let download_id = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute("UPDATE release SET grabbed_at = ?1 WHERE id = ?2", params![now(), release_id])?;
            tx.execute(
                "INSERT INTO download (item_id, release_id, protocol, name, state, total_bytes, created_at)
                 VALUES (?1, ?2, (SELECT protocol FROM release WHERE id = ?2), ?3, 'queued', ?4, ?5)",
                params![item_id, release_id, release_title, size, now()],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            id
        };
        self.lifecycle.transition(item_id, ItemState::Downloading, None)?;
        // Every other waiting episode the pack holds is tied to it now, before its own search runs:
        // one live download for each episode.
        if is_pack(&release_title) {
            self.tie_pack(download_id, item_id, &release_title)?;
        }
        let title_id: i64 =
            self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
        self.lifecycle.record("grabbed", Some(title_id), Some(item_id), None, &format!("Grabbed {release_title}"))?;
        self.queue_download(download_id, 10)?;
        Ok(Some(SearchOutcome::Grabbed { download_id, release_title, why: None }))
    }

    /// Grab one release chosen by a person, whatever the automatic rules said about it.
    ///
    /// Only a release on the blocklist is refused: it already failed once.
    /// For an item that has a file, the release replaces the file when its download is imported.
    pub fn grab_release(&self, release_id: i64) -> IndexerResult<SearchOutcome> {
        let (item_id, title, size, guid): (i64, String, i64, String) = self
            .db
            .read()?
            .query_row("SELECT item_id, title, size_bytes, guid FROM release WHERE id = ?1", [release_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?
            .ok_or(IndexerError::NotFound("The release"))?;
        if let Some(why) = hands_off::reason_for_item(&*self.db.read()?, item_id)? {
            return Err(IndexerError::Invalid(why));
        }
        // The person chose this release: that goes before every reason AlphaReign had not to take it,
        // also an earlier failure. It comes off the blocklist and is tried again.
        {
            let conn = self.db.write();
            self.forget_failure(&conn, Some(item_id), &guid)?;
            let same = "DELETE FROM blocklist WHERE rule_key IS NULL AND item_id = ?1 AND torrent_key = ?2";
            conn.execute(same, params![item_id, name_key(&title)])?;
        }
        self.unblock_by_rule(item_id, Some(&title))?;
        // With a file on disk the release replaces it: the file stays until the new one is imported.
        let replaces = match self.lifecycle.item_state(item_id)? {
            ItemState::Wanted => false,
            ItemState::Downloading => {
                return Err(IndexerError::Invalid("A release is already downloading. Stop it first.".into()));
            }
            ItemState::OnDisk => {
                let open: i64 = self.db.read()?.query_row(
                    "SELECT count(*) FROM download WHERE item_id = ?1 AND state NOT IN ('imported', 'failed', 'cancelled')",
                    [item_id],
                    |r| r.get(0),
                )?;
                if open > 0 {
                    return Err(IndexerError::Invalid("A replacement is already downloading. Stop it first.".into()));
                }
                true
            }
            ItemState::Watched => {
                return Err(IndexerError::Invalid(
                    "The file is watched and is about to be removed. Mark it as not watched to replace it.".into(),
                ));
            }
            // Picking a release by hand is also a way of asking for the item.
            _ => {
                self.lifecycle.transition(item_id, ItemState::Wanted, None)?;
                false
            }
        };
        let download_id = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute("UPDATE release SET grabbed_at = ?1 WHERE id = ?2", params![now(), release_id])?;
            tx.execute(
                "INSERT INTO download (item_id, release_id, protocol, name, state, total_bytes, created_at, is_upgrade, by_hand)
                 VALUES (?1, ?2, (SELECT protocol FROM release WHERE id = ?2), ?3, 'queued', ?4, ?5, ?6, 1)",
                params![item_id, release_id, title, size, now(), replaces],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            id
        };
        if !replaces {
            self.lifecycle.transition(item_id, ItemState::Downloading, None)?;
        }
        // A pack chosen by hand brings the other waiting episodes it holds too.
        if is_pack(&title) {
            self.tie_pack(download_id, item_id, &title)?;
        }
        let title_id: i64 =
            self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
        self.lifecycle.record(
            "grabbed",
            Some(title_id),
            Some(item_id),
            None,
            &if replaces {
                format!("Grabbed {title} to replace the file (chosen by hand)")
            } else {
                format!("Grabbed {title} (chosen by hand)")
            },
        )?;
        self.queue_download(download_id, 20)?;
        Ok(SearchOutcome::Grabbed { download_id, release_title: title, why: None })
    }

    /// Search the indexers for an item and store what is found, without grabbing anything.
    /// For a person who wants to choose. Returns how many releases the indexers gave.
    pub async fn search_only(&self, item_id: i64) -> IndexerResult<usize> {
        self.find_and_store(item_id, None, None, &[]).await.map(|asked| asked.found)
    }

    // ----- upgrades ---------------------------------------------------------

    /// Items whose file is below their profile's cutoff and may be replaced, least recently checked first.
    ///
    /// Only items that are kept qualify: a file in a just-in-time library is deleted
    /// after watching, so a better copy would be wasted effort.
    pub fn upgrade_candidates(&self, limit: i64) -> IndexerResult<Vec<i64>> {
        let jit_on = self.lifecycle_settings_jit()?;
        // (item id, file quality, profile qualities, cutoff, retention)
        type Row = (i64, Option<String>, String, Option<String>, String);
        let rows: Vec<Row> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT i.id, f.quality, p.qualities, p.cutoff, coalesce(t.retention, l.retention, 'keep')
                 FROM item i JOIN title t ON t.id = i.title_id JOIN library l ON l.id = t.library_id
                 JOIN quality_profile p ON p.id = coalesce(t.quality_profile_id, l.quality_profile_id)
                 JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
                 WHERE i.state = 'on_disk' AND p.upgrades_allowed = 1
                   AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
                   AND NOT EXISTS (SELECT 1 FROM download d WHERE d.item_id = i.id
                                   AND d.state NOT IN ('imported', 'failed', 'cancelled'))
                 ORDER BY coalesce(i.upgrade_checked_at, 0), i.id",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut candidates = Vec::new();
        for (item_id, quality, qualities, cutoff, retention) in rows {
            if jit_on && retention == "jit" {
                continue;
            }
            let qualities: Vec<String> = serde_json::from_str(&qualities).unwrap_or_default();
            let rank = |name: &str| qualities.iter().position(|q| q == name);
            // No cutoff means the best quality in the profile.
            let target = cutoff.as_deref().and_then(rank).unwrap_or(0);
            // A file whose quality is unknown or not in the profile counts as the worst.
            let current = quality.as_deref().and_then(rank).unwrap_or(usize::MAX);
            if current > target {
                candidates.push(item_id);
                if candidates.len() as i64 >= limit {
                    break;
                }
            }
        }
        Ok(candidates)
    }

    /// Episodes on disk, not yet watched, whose file is from another release group than their
    /// season started with, in libraries that keep to one group. Least recently checked first.
    pub fn group_upgrade_candidates(&self, limit: usize) -> IndexerResult<Vec<i64>> {
        // (item id, release name, release group)
        let rows: Vec<(i64, Option<String>, Option<String>)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT i.id, f.release_name, coalesce(f.release_group, f.anidb_group)
                 FROM item i JOIN title t ON t.id = i.title_id JOIN library l ON l.id = t.library_id
                 JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
                 WHERE i.state = 'on_disk' AND i.kind = 'episode' AND l.same_group = 1
                   AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
                   AND NOT EXISTS (SELECT 1 FROM download d WHERE d.item_id = i.id
                                   AND d.state NOT IN ('imported', 'failed', 'cancelled'))
                 ORDER BY coalesce(i.upgrade_checked_at, 0), i.id",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let mut candidates = Vec::new();
        for (item_id, name, group) in rows {
            let Some(wanted) = self.season_group(item_id)? else { continue };
            let current = preferences::group_of(name.as_deref().unwrap_or(""), group.as_deref());
            if !current.is_some_and(|current| preferences::same_group(&current, &wanted)) {
                candidates.push(item_id);
                if candidates.len() >= limit {
                    break;
                }
            }
        }
        Ok(candidates)
    }

    /// A text setting, read from the database. Empty when it is not set.
    fn text_setting(&self, key: &str) -> String {
        let raw: Option<String> = self
            .db
            .read()
            .ok()
            .and_then(|conn| {
                conn.query_row("SELECT value FROM setting WHERE key = ?1", [key], |r| r.get(0)).optional().ok()
            })
            .flatten();
        raw.and_then(|raw| serde_json::from_str::<String>(&raw).ok()).unwrap_or_default()
    }

    fn lifecycle_settings_jit(&self) -> IndexerResult<bool> {
        let raw: Option<String> = self
            .db
            .read()?
            .query_row("SELECT value FROM setting WHERE key = 'jit.enabled'", [], |r| r.get(0))
            .optional()?;
        Ok(raw.as_deref() == Some("true"))
    }

    /// Search for a better release of an item that is on disk, and grab it when there is one.
    /// The file on disk stays in place until the new one is imported.
    pub async fn search_upgrade(&self, item_id: i64) -> IndexerResult<Option<SearchOutcome>> {
        self.db.write().execute("UPDATE item SET upgrade_checked_at = ?1 WHERE id = ?2", params![now(), item_id])?;
        if self.may_better(item_id)?.is_some() {
            return Ok(None);
        }
        self.find_and_store(item_id, None, None, &[]).await?;
        let better = self.find_upgrade(item_id, false)?;
        better.map(|better| self.start_better(item_id, &better)).transpose()
    }

    /// The best stored release that is a better quality than the file, or of the group of its season.
    /// `has_dub`: the file has the dub that is wanted, so only a release that says it has it too.
    fn find_upgrade(&self, item_id: i64, has_dub: bool) -> IndexerResult<Option<night::Better>> {
        let (current, qualities, file_name, file_group, same_group): (
            Option<String>,
            String,
            Option<String>,
            Option<String>,
            bool,
        ) = self.db.read()?.query_row(
            "SELECT f.quality, p.qualities, f.release_name, coalesce(f.release_group, f.anidb_group), l.same_group FROM item i
             JOIN title t ON t.id = i.title_id
             JOIN library l ON l.id = t.library_id JOIN quality_profile p ON p.id = coalesce(t.quality_profile_id, l.quality_profile_id)
             JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL WHERE i.id = ?1 LIMIT 1",
            [item_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let qualities: Vec<String> = serde_json::from_str(&qualities).unwrap_or_default();
        let rank = |name: &str| qualities.iter().position(|q| q == name);
        let current_rank = current.as_deref().and_then(rank).unwrap_or(usize::MAX);
        // The group the season started with, when the file is from another group.
        let file_group = preferences::group_of(file_name.as_deref().unwrap_or(""), file_group.as_deref());
        let wanted_group = if same_group { self.season_group(item_id)? } else { None }
            .filter(|wanted| !file_group.as_deref().is_some_and(|have| preferences::same_group(have, wanted)));

        // What is preferred goes before quality: a file is not replaced by a better quality that
        // matches less of what the title and its library prefer.
        let title_id: i64 =
            self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
        let dubs = self.dubs_of(title_id)?;
        let entries: Vec<String> = {
            let title = self.catalog.title(title_id)?;
            let library = match title.library_id {
                Some(id) => self.catalog.library(id)?.release_preferences(),
                None => vec![],
            };
            title.preferences.into_iter().chain(library).collect()
        };
        // The group the season started with ranks above the list, as it does in a search.
        let season = if same_group { self.season_group(item_id)? } else { None };
        let beside = self.beside(item_id)?;
        let liking = |name: &str, group: Option<&str>| {
            codec::liking(&entries, season.as_deref(), name, group, beside.av1_is_asked_for, &dubs)
        };
        let file_liking = liking(file_name.as_deref().unwrap_or(""), file_group.as_deref());
        // The best allowed release that was not tried before and is a better quality than the file,
        // or is of the season's group at a quality that is not worse.
        let better = self.releases(item_id)?.into_iter().find(|r| {
            let Some(release_rank) = r.quality.as_deref().and_then(rank) else { return false };
            // One that is only dubbed may have lost the original sound, which the file has.
            if (has_dub && !dubs.says_both(&r.title)) || night::only_dubbed(&r.title) {
                return false;
            }
            if liking(&r.title, r.release_group.as_deref()) < file_liking {
                return false;
            }
            let right_group = wanted_group.as_deref().is_some_and(|wanted| {
                r.release_group.as_deref().is_some_and(|got| preferences::same_group(got, wanted))
            });
            r.rejected_reason.is_none()
                && r.grabbed_at.is_none()
                && beside.may_better_quality(&r.title, r.quality.as_deref())
                && (release_rank < current_rank || (right_group && release_rank <= current_rank))
        });
        let Some(release) = better else { return Ok(None) };
        let same = release.quality.as_deref() == current.as_deref();
        let (wish, message) = match &wanted_group {
            Some(group) if same => {
                (Wish::Group, format!("Grabbed {} to keep the season with the release group {group}", release.title))
            }
            _ => (
                Wish::Quality,
                format!(
                    "Grabbed {} as an upgrade from {}",
                    release.title,
                    current.as_deref().unwrap_or("an unknown quality")
                ),
            ),
        };
        let why = release.behind.as_deref().map(codec::taken_although);
        Ok(Some(night::Better { release, wish, message, why, season: None }))
    }

    /// Start the download of a release that is to better the file there. The file stays until it is imported.
    fn start_better(&self, item_id: i64, better: &night::Better) -> IndexerResult<SearchOutcome> {
        let night::Better { release, wish, message, why, season } = better;
        if let Some(season) = season {
            return self.take_dub_pack(item_id, release.id, &release.title, season, why.clone());
        }
        let download_id = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute("UPDATE release SET grabbed_at = ?1 WHERE id = ?2", params![now(), release.id])?;
            tx.execute(
                "INSERT INTO download (item_id, release_id, protocol, name, state, total_bytes, created_at, is_upgrade, wish)
                 VALUES (?1, ?2, (SELECT protocol FROM release WHERE id = ?2), ?3, 'queued', ?4, ?5, 1, ?6)",
                params![item_id, release.id, release.title, release.size_bytes, now(), wish.as_str()],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            id
        };
        let title_id: i64 =
            self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
        self.lifecycle.record("grabbed", Some(title_id), Some(item_id), None, message)?;
        self.queue_download(download_id, 0)?;
        Ok(SearchOutcome::Grabbed { download_id, release_title: release.title.clone(), why: why.clone() })
    }

    /// Whether another release may be taken now for an item whose file a rule does not want.
    pub fn may_take_another(&self, item_id: i64) -> IndexerResult<bool> {
        Ok(self.lifecycle.item_state(item_id)? == ItemState::OnDisk
            && !hands_off::item(&self.db, item_id)?
            && !self.has_open_download(item_id)?
            && self.grabs_paused_until(item_id)?.is_none())
    }

    /// Look for another release for an item whose file a rule does not want: of this item alone, no pack.
    /// It has at least the same place in the quality profile and the same size of picture; its name must
    /// not be refused by `skip`. Nothing is taken yet: see [`Self::take_another`].
    pub async fn look_for_another(
        &self,
        item_id: i64,
        height: u32,
        skip: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> IndexerResult<Option<Release>> {
        if !self.may_take_another(item_id)? {
            return Ok(None);
        }
        self.find_and_store(item_id, None, None, &[]).await?;
        let as_good = self.as_good(item_id, height, skip)?;
        Ok(self
            .releases(item_id)?
            .into_iter()
            .find(|r| r.rejected_reason.is_none() && !r.pack && !r.other_episode && as_good(r)))
    }

    /// Search for packs of the season of an episode whose file a rule does not want, and keep what is
    /// found for it and for the episodes of `also`. False when its season has not wholly aired.
    pub async fn look_for_packs(&self, item_id: i64, also: &[i64]) -> IndexerResult<bool> {
        let Some(info) = self.season_info(item_id)?.filter(|info| info.fully_aired) else { return Ok(false) };
        let mut others = Vec::new();
        for id in also {
            // After a pack did not hold an episode, an ordinary search takes none for it; nor does a rule.
            if self.packs_refused(*id)?.is_none_or(|why| why == PACK_BRINGS_LITTLE) {
                others.push(*id);
            }
        }
        self.find_and_store(item_id, None, SeasonAsk::packs(info.season), &others).await?;
        Ok(true)
    }

    /// The best pack of an episode's season that was found and may take the place of its file, as in
    /// [`Self::look_for_another`]. With `name`, only that release. How many episodes are wanted does not
    /// matter here. A pack of several seasons is never taken for this.
    pub fn another_pack(
        &self,
        item_id: i64,
        height: u32,
        skip: &(dyn Fn(&str) -> bool + Send + Sync),
        name: Option<&str>,
    ) -> IndexerResult<Option<Release>> {
        let as_good = self.as_good(item_id, height, skip)?;
        let mut packs: Vec<Release> = self
            .releases(item_id)?
            .into_iter()
            .filter(|r| {
                r.pack
                    && r.rejected_reason.as_deref().is_none_or(|why| why == PACK_BRINGS_LITTLE)
                    && r.preferred.iter().any(|p| p == preferences::WHOLE_SEASON)
                    && matches!(decision::pack_seasons(&r.title), Some((decision::PackSeasons::One(_), _)))
                    && name.is_none_or(|name| name == r.title)
                    && as_good(r)
            })
            .collect();
        packs.sort_by_key(|r| std::cmp::Reverse(r.score));
        Ok(packs.into_iter().next())
    }

    /// Whether a release was not tried yet and is by its name as good as the file of the item.
    fn as_good<'a>(
        &self,
        item_id: i64,
        height: u32,
        skip: &'a (dyn Fn(&str) -> bool + Send + Sync),
    ) -> IndexerResult<impl Fn(&Release) -> bool + 'a> {
        let (title_id, current, file_name): (i64, Option<String>, Option<String>) = self.db.read()?.query_row(
            "SELECT i.title_id, f.quality, f.release_name FROM item i
               JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL WHERE i.id = ?1 ORDER BY f.id DESC LIMIT 1",
            [item_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let qualities = self.catalog.effective_quality_profile(title_id)?.qualities;
        let place = move |name: &str| qualities.iter().position(|q| q == name);
        let current_rank = current.as_deref().and_then(&place).unwrap_or(usize::MAX);
        let own = file_name.as_deref().map(name_key);
        Ok(move |r: &Release| {
            let Some(quality) = r.quality.as_deref() else { return false };
            r.grabbed_at.is_none()
                && place(quality).is_some_and(|rank| rank <= current_rank)
                && lines_of(quality) >= height
                && Some(name_key(&r.title)) != own
                && !skip(&r.title)
        })
    }

    /// Take a release that is to replace the file of an item, or a season pack for it and the episodes of
    /// `also`. The files stay until the new ones are in their place. `why` goes into the history. The
    /// download waits for [`Self::start_download`], so that its cases can be tied to it first.
    pub fn take_another(&self, item_id: i64, release: &Release, also: &[i64], why: &str) -> IndexerResult<i64> {
        let title_id: i64 =
            self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
        let download_id = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            for id in std::iter::once(&item_id).chain(also) {
                tx.execute(
                    "UPDATE release SET grabbed_at = ?1
                      WHERE item_id = ?2 AND guid = (SELECT guid FROM release WHERE id = ?3)",
                    params![now(), id, release.id],
                )?;
            }
            tx.execute(
                "INSERT INTO download (item_id, release_id, protocol, name, state, total_bytes, created_at, is_upgrade, for_rule)
                 VALUES (?1, ?2, (SELECT protocol FROM release WHERE id = ?2), ?3, 'queued', ?4, ?5, 1, ?6)",
                params![item_id, release.id, release.title, release.size_bytes, now(), if release.pack { 2 } else { 1 }],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            id
        };
        let message = match also.len() {
            0 => format!("Grabbed {} in place of the file there: {why}", release.title),
            more => format!("Grabbed {} in place of the files of {} episodes: {why}", release.title, more + 1),
        };
        self.lifecycle.record("grabbed", Some(title_id), Some(item_id), None, &message)?;
        Ok(download_id)
    }

    /// Begin a download of [`Self::take_another`].
    pub fn start_download(&self, download_id: i64) -> IndexerResult<()> {
        self.queue_download(download_id, 0)
    }

    /// A season pack for a rule came to nothing. What that says of the release holds for each episode it was
    /// for; one that is not at fault may be taken again.
    pub fn pack_for_rules_failed(&self, download_id: i64, item_id: i64) -> IndexerResult<()> {
        self.db.write().execute(
            "UPDATE release SET grabbed_at = NULL,
                    rejected_reason = coalesce((SELECT own.rejected_reason FROM download d JOIN release own ON own.id = d.release_id
                                                 WHERE d.id = ?1 AND own.rejected_reason LIKE 'It failed to download:%'), rejected_reason)
              WHERE item_id = ?2 AND guid = (SELECT own.guid FROM download d JOIN release own ON own.id = d.release_id WHERE d.id = ?1)
                AND EXISTS (SELECT 1 FROM download WHERE id = ?1 AND for_rule = 2)",
            params![download_id, item_id],
        )?;
        Ok(())
    }

    pub fn has_open_download(&self, item_id: i64) -> IndexerResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM download WHERE item_id = ?1 AND state NOT IN ('imported', 'failed', 'cancelled'))
                 OR EXISTS(SELECT 1 FROM pack_item p JOIN download d ON d.id = p.download_id
                            WHERE p.item_id = ?1 AND d.state NOT IN ('imported', 'failed', 'cancelled'))",
            [item_id],
            |r| r.get(0),
        )?)
    }

    /// A download brought a file a rule does not want in the place of the one that is there: it is put
    /// on the blocklist for the item, and the file that is there stays.
    pub fn refused_by_rule(&self, download_id: i64, item_id: i64, reason: &str) -> IndexerResult<()> {
        let (name, title_id): (String, i64) = self.db.read()?.query_row(
            "SELECT d.name, i.title_id FROM download d JOIN item i ON i.id = ?2 WHERE d.id = ?1",
            params![download_id, item_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        self.block_by_rule(item_id, &name, reason)?;
        self.release_waiting(download_id, Some(reason))?;
        let message = format!("{name} was not put in the place of the file there: {reason}");
        self.lifecycle.record("file_rule", Some(title_id), Some(item_id), None, &message)?;
        Ok(())
    }

    /// Episodes that waited for download `download_id` look for a release of their own again.
    /// Call it when that download failed or was stopped. With a `reason` the release is also
    /// ruled out for them, so they do not choose the same failed pack.
    pub fn release_waiting(&self, download_id: i64, reason: Option<&str>) -> IndexerResult<usize> {
        let waiting: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT id FROM item WHERE pack_download_id = ?1")?;
            stmt.query_map([download_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for item_id in &waiting {
            self.db.write().execute("UPDATE item SET pack_download_id = NULL WHERE id = ?1", [item_id])?;
            if let Some(reason) = reason {
                self.db.write().execute(
                    "UPDATE release SET rejected_reason = ?1
                      WHERE item_id = ?2 AND guid = (SELECT r.guid FROM download d JOIN release r ON r.id = d.release_id WHERE d.id = ?3)",
                    params![format!("It failed to download: {reason}"), item_id, download_id],
                )?;
            } else {
                // The release itself is fine: it may be chosen again.
                self.db.write().execute(
                    "UPDATE release SET grabbed_at = NULL
                      WHERE item_id = ?1 AND guid = (SELECT r.guid FROM download d JOIN release r ON r.id = d.release_id WHERE d.id = ?2)",
                    params![item_id, download_id],
                )?;
            }
            if self.lifecycle.item_state(*item_id)? != ItemState::Downloading {
                continue;
            }
            self.lifecycle.transition(
                *item_id,
                ItemState::Wanted,
                Some("The release it waited for did not arrive."),
            )?;
            if self.grab_best(*item_id)?.is_none() {
                self.jobs.enqueue(JOB_SEARCH_ITEM, json!({"itemId": item_id}), 10)?;
            }
        }
        Ok(waiting.len())
    }

    /// A download's file list became known. When it was taken as a pack and holds one video or
    /// none, it is one episode: the other episodes that wait for it are freed at once and
    /// searched for on their own. Nothing is blocked. Returns how many were freed.
    pub fn pack_files_known(&self, download_id: i64, videos: usize) -> IndexerResult<usize> {
        if videos > 1 {
            return Ok(0);
        }
        let waiting: i64 =
            self.db
                .read()?
                .query_row("SELECT count(*) FROM item WHERE pack_download_id = ?1", [download_id], |r| r.get(0))?;
        if waiting == 0 {
            return Ok(0);
        }
        tracing::warn!(
            download = download_id,
            videos,
            waiting,
            "a release taken as a season pack holds one episode; the others are searched for on their own"
        );
        self.release_waiting(download_id, None)
    }

    /// A download of several videos, whose file names are known before its data is fetched (a
    /// torrent, once its metadata came). When every video names an episode and none of them is
    /// the one the download was taken for, the reason to stop it now: it would be fetched only
    /// to be refused at import. `None` when it may hold the episode, or the names do not tell.
    /// Matching is generous: any ordering the episode has counts (TMDB's, the other one, the
    /// number from the first episode), so a pack is never stopped for being numbered another way.
    pub fn pack_lacks_episode(&self, download_id: i64, files: &[String]) -> IndexerResult<Option<String>> {
        let videos: Vec<&str> = files
            .iter()
            .map(|path| path.rsplit(['/', '\\']).next().unwrap_or(path))
            .filter(|name| !name.to_lowercase().contains("sample"))
            .collect();
        if videos.len() < 2 {
            return Ok(None);
        }
        // A pack for a rule or for a dub is stopped when it holds none of the episodes it was taken for.
        let wanted: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT item_id FROM download WHERE id = ?1 AND for_rule != 2
                 UNION SELECT c.item_id FROM file_case c JOIN download d ON d.id = c.download_id
                        WHERE d.id = ?1 AND d.for_rule = 2 AND c.state = 'downloading'
                 UNION SELECT item_id FROM pack_item WHERE download_id = ?1
                 UNION SELECT id FROM item WHERE pack_download_id = ?1
                                             AND EXISTS (SELECT 1 FROM pack_item WHERE download_id = ?1)",
            )?;
            stmt.query_map([download_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let mut lacks = None;
        for item_id in wanted {
            let Some(reason) = self.videos_lack_episode(item_id, &videos)? else { return Ok(None) };
            lacks = lacks.or(Some(reason));
        }
        Ok(lacks)
    }

    fn videos_lack_episode(&self, item_id: i64, videos: &[&str]) -> IndexerResult<Option<String>> {
        type Wanted = (i64, i64, i64, Option<i64>, Option<i64>, Option<i64>, String, Option<String>, String);
        let wanted: Option<Wanted> = self
            .db
            .read()?
            .query_row(
                "SELECT t.id, i.season_number, i.episode_number, i.absolute_number, i.alt_season, i.alt_episode,
                        t.name, t.original_name, coalesce(l.kind, '')
                   FROM item i JOIN title t ON t.id = i.title_id LEFT JOIN library l ON l.id = t.library_id
                  WHERE i.id = ?1 AND i.kind = 'episode'",
                [item_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .optional()?;
        let Some((title_id, season, episode, absolute, alt_season, alt_episode, name, original, library_kind)) = wanted
        else {
            return Ok(None);
        };
        let mut names = vec![name];
        names.extend(original);
        {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT name FROM title_alias WHERE title_id = ?1")?;
            names.extend(stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?);
        }
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let anime = library_kind == "anime";
        let is_wanted = |own_season: Option<i64>, numbers: &[i64]| {
            let has = |n: Option<i64>| n.is_some_and(|n| numbers.contains(&n));
            match own_season {
                Some(s) => (s == season && has(Some(episode))) || (Some(s) == alt_season && has(alt_episode)),
                None => has(absolute) || has(Some(episode)) || has(alt_episode),
            }
        };
        for video in videos {
            // (season named, numbers); no season for numbers counted from the first episode.
            let named: Option<(Option<i64>, Vec<i64>)> =
                match ar_parser::parse_episode(video).filter(|p| !p.full_season && !p.episodes.is_empty()) {
                    Some(p) => {
                        let by_name = ar_parser::season_named(&p.release.title, &name_refs);
                        let own = match by_name {
                            Some(named) if p.season <= 1 => i64::from(named),
                            _ => i64::from(p.season),
                        };
                        Some((Some(own), p.episodes.iter().map(|e| i64::from(*e)).collect()))
                    }
                    None if anime => ar_parser::parse_anime(video).map(|p| {
                        let season = p.season.or_else(|| ar_parser::season_named(&p.title, &name_refs));
                        (season.map(i64::from), p.episodes.iter().map(|e| i64::from(*e)).collect())
                    }),
                    None => None,
                };
            let Some((own_season, numbers)) = named else {
                // A file that names no episode may be this one.
                return Ok(None);
            };
            if is_wanted(own_season, numbers.as_slice()) {
                return Ok(None);
            }
        }
        Ok(Some(format!(
            "{NO_FILE_FOR_EPISODE} season {season} episode {episode}: its file list names only other episodes."
        )))
    }

    /// The same for every unfinished download of `item_id`, which is about to be stopped.
    pub fn release_waiting_for_item(&self, item_id: i64) -> IndexerResult<usize> {
        let downloads: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id FROM download WHERE item_id = ?1 AND state NOT IN ('imported', 'failed', 'cancelled')",
            )?;
            stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let mut released = 0;
        for download in downloads {
            released += self.release_waiting(download, None)?;
        }
        Ok(released)
    }

    /// The import of a finished download failed its last attempt with `error` (a file system
    /// error, say). The download is marked failed with a reason a person can read, and its items
    /// are freed as after any failed download: nothing stays "Downloading" for ever. The release
    /// is kept off for a while only, since the fault may be AlphaReign's. Its files are left
    /// where they are. A download that is no longer importing is left alone.
    pub fn import_failed_for_good(&self, download_id: i64, error: &str) -> IndexerResult<bool> {
        let reason = format!("The download could not be put in the library: {error}");
        let changed = self.db.write().execute(
            "UPDATE download SET state = 'failed', error = ?2, finished_at = coalesce(finished_at, ?3)
              WHERE id = ?1 AND state = 'importing'",
            params![download_id, reason, now()],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        self.download_failed(download_id, &reason, Blame::Moment)?;
        Ok(true)
    }

    /// A download failed or was stopped: put its release on the blocklist as `blame` says, and
    /// move to the next best release, or search again when none is left.
    pub fn download_failed(&self, download_id: i64, reason: &str, blame: Blame) -> IndexerResult<()> {
        // It is over, also when the downloader is still stopping it: the next release may start.
        self.db.write().execute(
            "UPDATE download SET state = 'cancelled', finished_at = coalesce(finished_at, ?2)
              WHERE id = ?1 AND state NOT IN ('imported', 'failed', 'cancelled')",
            params![download_id, now()],
        )?;
        let (item_id, release_id): (i64, Option<i64>) = self.db.read()?.query_row(
            "SELECT item_id, release_id FROM download WHERE id = ?1",
            [download_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        self.release_waiting(download_id, Some(reason))?;
        let failed: Option<(i64, String)> = self
            .db
            .read()?
            .query_row(
                "SELECT i.title_id, d.name FROM download d JOIN item i ON i.id = d.item_id WHERE d.id = ?1",
                [download_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((title_id, name)) = failed {
            self.lifecycle.record(
                "download_failed",
                Some(title_id),
                Some(item_id),
                None,
                &format!("The download of {name} failed: {reason}"),
            )?;
        }
        if let Some(release_id) = release_id {
            self.block(release_id, reason, blame)?;
        }
        if self.lifecycle.item_state(item_id)? != ItemState::Downloading {
            // Cancelled in the meantime: nothing to retry.
            return Ok(());
        }
        self.lifecycle.transition(
            item_id,
            ItemState::Wanted,
            Some("The last download failed; trying the next release."),
        )?;
        if let Some(until) = self.grabs_paused_until(item_id)? {
            self.hold_for_pause(item_id, until, 0)?;
            return Ok(());
        }
        if self.grab_best(item_id)?.is_none() {
            self.jobs.enqueue(JOB_SEARCH_ITEM, json!({"itemId": item_id}), 10)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod language_tests {
    use super::taken_languages;

    #[test]
    fn the_languages_taken_are_the_setting_and_the_titles_own() {
        assert_eq!(taken_languages("en", Some("ja")), Some(vec!["en".to_string(), "ja".to_string()]));
        assert_eq!(taken_languages(" EN , pt-BR ", Some("cn")).unwrap(), ["en", "pt", "zh"]);
        assert_eq!(taken_languages("", Some("fr")).unwrap(), ["fr"]);
        // Every language is taken when the setting says so, or the title's is not known.
        assert_eq!(taken_languages("en, any", Some("fr")), None);
        assert_eq!(taken_languages("en", None), None);
        assert_eq!(taken_languages("en", Some(" ")), None);
    }
}

#[cfg(test)]
mod name_tests {
    use super::words_to_search;

    #[test]
    fn a_search_by_words_uses_the_names_that_differ() {
        let names = [
            "Overgeared",
            "テムパル～アイテムの力～",
            "Overgeared ~The Power of Items~",
            "Overgeared: The Power of Items",
            "TEMPAL ~Item no Chikara~",
            "Tempal Item no Chikara",
            "Tempal: The Power of Items",
        ];
        assert_eq!(
            words_to_search(&names, 3),
            ["Overgeared", "TEMPAL ~Item no Chikara~", "Tempal: The Power of Items"]
        );
        assert_eq!(words_to_search(&names, 1), ["Overgeared"]);
        assert!(words_to_search(&["薬屋のひとりごと"], 3).is_empty());
    }
}

#[cfg(test)]
mod seeder_tests {
    use super::{SiteAsk, decision, most_site_calls_for_episode, seeder_bonus, site_asks_for_episode};

    #[test]
    fn a_site_is_asked_for_an_episode_in_each_way_it_is_written() {
        // One long season in the catalogue, three seasons in the other ordering: a release is
        // named "Title - 55" or "Title S03E07", and a site finds only the words it is given.
        let qualities: Vec<String> = Vec::new();
        let names = [
            "The Apothecary Diaries",
            "薬屋のひとりごと",
            "Apothecary's Soliloquy",
            "Kusuriya no Hitorigoto",
            "Kusuriya no Hitorigoto 2nd Season",
            "Les Carnets de l'apothicaire",
        ];
        let episode = |alt, absolute| decision::WantedEpisode {
            names: &names,
            year: Some(2023),
            qualities: &qualities,
            season: 1,
            episode: 55,
            runtime_minutes: None,
            absolute,
            alt,
            air_date: None,
        };
        let asks = site_asks_for_episode(&names, &episode(Some((3, 7)), Some(55)), true);
        assert_eq!(
            asks,
            vec![
                SiteAsk::Count("The Apothecary Diaries", 55),
                SiteAsk::Numbered("The Apothecary Diaries", 3, 7),
                SiteAsk::Count("Apothecary's Soliloquy", 55),
                SiteAsk::Numbered("Apothecary's Soliloquy", 3, 7),
                SiteAsk::Count("Kusuriya no Hitorigoto", 55),
                SiteAsk::Numbered("Kusuriya no Hitorigoto", 3, 7),
            ]
        );
        // No other ordering: the catalogue's own season and episode.
        let asks = site_asks_for_episode(&names, &episode(None, Some(55)), true);
        assert_eq!(asks[1], SiteAsk::Numbered("The Apothecary Diaries", 1, 55));
        // Outside an anime library the count is not asked.
        let asks = site_asks_for_episode(&names, &episode(Some((3, 7)), Some(55)), false);
        assert_eq!(asks.len(), 3);
        assert!(asks.iter().all(|ask| matches!(ask, SiteAsk::Numbered(_, 3, 7))));
        // A title with only a name in another script is still asked by it.
        let only = ["薬屋のひとりごと"];
        assert_eq!(site_asks_for_episode(&only, &episode(None, None), false).len(), 1);

        // The daily limit counts the most a search can cost: six exact asks, and the title alone
        // under two names when they find nothing.
        assert_eq!(most_site_calls_for_episode(&names, &episode(Some((3, 7)), Some(55)), true), 8);
        assert_eq!(most_site_calls_for_episode(&only, &episode(None, None), false), 1);
    }

    #[test]
    fn a_site_is_asked_for_an_episode_of_a_third_season_by_its_count_and_its_season() {
        // TMDB's season 1 episode 56 is season 3 episode 8 where releases count three seasons.
        let qualities: Vec<String> = Vec::new();
        let names = ["Made Up Show", "Tsukurareta Bangumi"];
        let episode = decision::WantedEpisode {
            names: &names,
            year: None,
            qualities: &qualities,
            season: 1,
            episode: 56,
            runtime_minutes: None,
            absolute: Some(56),
            alt: Some((3, 8)),
            air_date: None,
        };
        assert_eq!(
            site_asks_for_episode(&names, &episode, true),
            vec![
                SiteAsk::Count("Made Up Show", 56),
                SiteAsk::Numbered("Made Up Show", 3, 8),
                SiteAsk::Count("Tsukurareta Bangumi", 56),
                SiteAsk::Numbered("Tsukurareta Bangumi", 3, 8),
            ]
        );
    }

    #[test]
    fn more_seeders_gain_more_but_never_as_much_as_a_proper() {
        assert_eq!(seeder_bonus(None), 0);
        assert_eq!(seeder_bonus(Some(0)), 0);
        assert!(seeder_bonus(Some(3)) < seeder_bonus(Some(50)));
        assert!(seeder_bonus(Some(50)) < seeder_bonus(Some(600)));
        assert!(seeder_bonus(Some(1_000_000)) <= 40);
    }
}

/// Whether two addresses are the same server: scheme, name and port.
pub fn same_origin(a: &str, b: &str) -> bool {
    let origin = |text: &str| {
        reqwest::Url::parse(text.trim()).ok().map(|url| {
            (url.scheme().to_string(), url.host_str().unwrap_or_default().to_string(), url.port_or_known_default())
        })
    };
    origin(a).is_some_and(|a| Some(a) == origin(b))
}
