//! The catalogue: libraries, titles and the items that can have a file.
//!
//! A title stays in the catalogue for good. Whether a file is on disk is a
//! property of its items, so deleting a file never removes metadata.

pub mod details;
pub mod musicbrainz;
mod subtitles;
pub mod tmdb;
pub mod type_fields;

pub use subtitles::{SUBTITLE_EXTENSIONS, downloaded_subtitles, subtitle_siblings};

use std::path::{Path, PathBuf};

use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, Settings, now};
use serde::Serialize;

pub use tmdb::{Browse, FEW_VOTES, ListPage, Tmdb, TmdbEpisode, TmdbMovie, TmdbShow};

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("the metadata source is not set up: {0}")]
    NotConfigured(String),
    #[error("the metadata source could not be reached: {0}")]
    Upstream(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

pub type CatalogResult<T> = Result<T, CatalogError>;

/// Where a title was found: in the catalogue already, or only at TMDB, by its id there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Found {
    Here(i64),
    AtTmdb(i64),
}

/// The qualities a profile may hold, best first. The same names the parser gives.
pub const KNOWN_QUALITIES: &[&str] = &[
    "Remux-2160p",
    "Bluray-2160p",
    "WEB-2160p",
    "HDTV-2160p",
    "Remux-1080p",
    "Bluray-1080p",
    "WEB-1080p",
    "HDTV-1080p",
    "Bluray-720p",
    "WEB-720p",
    "HDTV-720p",
    "Bluray-480p",
    "WEB-480p",
    "DVD",
    "SDTV",
    "Raw-HD",
    "BR-DISK",
    "CAM",
    "Unknown",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityProfile {
    pub id: i64,
    pub name: String,
    /// Allowed qualities, best first.
    pub qualities: Vec<String>,
    /// The quality at which a file is good enough. `None` means the best one in the profile.
    pub cutoff: Option<String>,
    pub upgrades_allowed: bool,
    /// A release whose custom format score is below this is not taken.
    pub min_format_score: i64,
    /// Custom format id to its score in this profile.
    pub format_scores: std::collections::BTreeMap<i64, i64>,
    /// How many libraries use the profile.
    pub library_count: i64,
    /// How many titles use the profile as their own.
    pub title_count: i64,
    /// One of the four levels AlphaReign comes with: Any, 4K, 1080p, 720p.
    pub built_in: bool,
}

/// What a person may set on a quality profile.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityProfileInput {
    pub name: String,
    pub qualities: Vec<String>,
    #[serde(default)]
    pub cutoff: Option<String>,
    #[serde(default)]
    pub upgrades_allowed: bool,
    #[serde(default)]
    pub min_format_score: i64,
    #[serde(default)]
    pub format_scores: std::collections::BTreeMap<i64, i64>,
}

/// How a library converts videos with ffmpeg after they are imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversion {
    /// `keep`, `h264` or `h265`.
    pub video: String,
    /// The most lines the picture may have: 0 for no limit, else 2160, 1080, 720 or 480.
    pub max_height: i64,
    /// `keep`, `aac` (stereo) or `ac3` (5.1).
    pub audio: String,
    /// `mkv` or `mp4`.
    pub container: String,
    /// `high`, `medium` or `small`: the trade between picture quality and file size.
    pub quality: String,
}

impl Conversion {
    pub fn check(&self) -> Result<(), String> {
        let one_of = |value: &str, allowed: &[&str], what: &str| {
            if allowed.contains(&value) {
                Ok(())
            } else {
                Err(format!("The {what} must be one of: {}.", allowed.join(", ")))
            }
        };
        one_of(&self.video, &["keep", "h264", "h265"], "video format")?;
        one_of(&self.audio, &["keep", "aac", "ac3"], "sound format")?;
        one_of(&self.container, &["mkv", "mp4"], "file type")?;
        one_of(&self.quality, &["high", "medium", "small"], "quality")?;
        if ![0, 480, 720, 1080, 2160].contains(&self.max_height) {
            return Err("The largest picture must be 480, 720, 1080 or 2160 lines, or 0 for no limit.".into());
        }
        if self.video == "keep" && self.max_height > 0 {
            return Err(
                "To make the picture smaller, choose a video format: a picture cannot be resized and kept as it is."
                    .into(),
            );
        }
        Ok(())
    }
}

/// The most release preferences a library may have, and the most a title may have of its own.
/// Together they are the most the score has room for.
pub const MAX_LIBRARY_PREFERENCES: usize = 12;
pub const MAX_TITLE_PREFERENCES: usize = 8;
/// The most things a library or a title may require of a release.
pub const MAX_REQUIREMENTS: usize = 8;

/// Check a list of preferences or requirements and tidy it: no empty entries, none twice.
/// An entry is a word or phrase, or several divided by `|`.
fn clean_entries(entries: &[String], most: usize, what: &str) -> CatalogResult<Vec<String>> {
    let mut clean: Vec<String> = Vec::new();
    for entry in entries {
        let parts: Vec<&str> = entry.split('|').map(str::trim).filter(|part| !part.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let entry = parts.join(" | ");
        if entry.chars().count() > 120 {
            return Err(CatalogError::Invalid(format!("A {what} must be 120 characters or fewer.")));
        }
        if let Some(part) = parts.iter().find(|part| !part.chars().any(char::is_alphanumeric)) {
            return Err(CatalogError::Invalid(format!("“{part}” needs at least one letter or digit.")));
        }
        if !clean.iter().any(|known| known.eq_ignore_ascii_case(&entry)) {
            clean.push(entry);
        }
    }
    if clean.len() > most {
        return Err(CatalogError::Invalid(format!("There can be {most} of these at most.")));
    }
    Ok(clean)
}

fn to_json(list: &[String]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".into())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub folder: String,
    pub retention: String,
    pub keep_ahead: Option<i64>,
    pub quality_profile_id: i64,
    pub title_count: i64,
    /// Where a request goes that names no library. One library of each kind has this.
    pub is_default: bool,
    /// What the library prefers in a release, best first: release groups, words, languages.
    pub preferences: Vec<String>,
    /// What a release must have to be taken at all.
    pub required: Vec<String>,
    /// Words a release must not have: one that has any of them is not taken.
    pub forbidden: Vec<String>,
    /// Take later episodes from the release group the season started with.
    pub same_group: bool,
    /// Episodes go in "Season 01" folders. Off puts them straight in the series folder.
    pub season_folders: bool,
    /// The indexers the library prefers, by id, best first.
    pub indexers: Vec<i64>,
    /// Search only the indexers in that list.
    pub indexers_only: bool,
    /// Just-in-time works a season at a time: the season being watched is fetched whole and
    /// kept until all of it is watched.
    pub by_season: bool,
    /// How the library converts the videos that come in. `None` leaves them as they are.
    pub convert: Option<Conversion>,
    /// The subtitle languages of this library, when it has its own. `None` takes the setting for all.
    pub subtitle_languages: Option<String>,
    /// The settings only this type of library has.
    pub type_settings: TypeSettings,
}

/// What a release name says when it has the sound in more than one language, the dub among them.
pub const DUAL_AUDIO: &str = "Dual Audio | Multi Audio | Dual | Dubbed | Dub | English Dub";

/// The values of an anime library's `dualAudio`, with a name for each.
const DUAL_AUDIO_CHOICES: &[(&str, &str)] =
    &[("any", "Take any sound"), ("prefer", "Prefer dual audio"), ("require", "Only dual audio")];

/// Whether an entry of what is preferred or required asks for the dub: one of its words is one of [`DUAL_AUDIO`].
pub fn asks_for_dub(entry: &str) -> bool {
    let plain = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let known: Vec<String> = DUAL_AUDIO.split('|').map(plain).collect();
    entry.split('|').map(plain).any(|part| known.contains(&part))
}

/// The settings that only one type of library has. Each type uses its own part and the rest
/// stays at its default. `None` takes the setting made for the whole app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TypeSettings {
    /// Anime: releases with the dub beside the original sound. `any`, `prefer` or `require`.
    pub dual_audio: String,
    /// Anime: ask AniDB what the files of this library are. AniDB must also be set up for the app.
    pub anidb: bool,
    /// Anime: also search by the number counted from the first episode ("Show - 37").
    pub absolute_numbers: bool,
    /// Movies: days to wait after a movie comes out before it is searched for.
    pub search_after_days: Option<i64>,
    /// Movies: the largest movie in GB. Series and anime: the largest episode. 0 is no limit.
    pub max_gb: Option<i64>,
    /// Music: the kinds of albums to list ("album, ep").
    pub album_kinds: Option<String>,
    /// Music: refuse an album with tracks missing.
    pub check_complete: Option<bool>,
    /// Music: write tags in new albums.
    pub write_tags: Option<bool>,
}

impl Default for TypeSettings {
    fn default() -> Self {
        Self {
            dual_audio: "any".into(),
            anidb: true,
            absolute_numbers: true,
            search_after_days: None,
            max_gb: None,
            album_kinds: None,
            check_complete: None,
            write_tags: None,
        }
    }
}

impl TypeSettings {
    /// Check the values and keep only what a library of this kind uses.
    pub fn for_kind(&self, kind: &str) -> CatalogResult<Self> {
        let invalid = |text: &str| Err(CatalogError::Invalid(text.into()));
        let mut kept = Self::default();
        if kind == "anime" {
            if !DUAL_AUDIO_CHOICES.iter().any(|(value, _)| *value == self.dual_audio) {
                return invalid("Dual audio must be any, prefer or require.");
            }
            kept.dual_audio = self.dual_audio.clone();
            kept.anidb = self.anidb;
            kept.absolute_numbers = self.absolute_numbers;
        }
        if kind == "movie" {
            if self.search_after_days.is_some_and(|days| !(0..=365).contains(&days)) {
                return invalid("The days to wait after a movie comes out must be 0 to 365.");
            }
            kept.search_after_days = self.search_after_days;
        }
        if kind != "music" {
            if self.max_gb.is_some_and(|gb| !(0..=1000).contains(&gb)) {
                return invalid("The largest size must be 0 to 1000 GB.");
            }
            kept.max_gb = self.max_gb;
        } else {
            let kinds = self.album_kinds.as_deref().map(str::trim).filter(|text| !text.is_empty());
            if kinds.is_some_and(|text| text.len() > 100) {
                return invalid("That is too long for a list of album kinds.");
            }
            kept.album_kinds = kinds.map(str::to_string);
            kept.check_complete = self.check_complete;
            kept.write_tags = self.write_tags;
        }
        Ok(kept)
    }
}

impl Library {
    /// What the library prefers in a release, best first, with what its type settings add.
    pub fn release_preferences(&self) -> Vec<String> {
        let dub = (self.kind == "anime" && self.type_settings.dual_audio == "prefer").then(|| DUAL_AUDIO.to_string());
        dub.into_iter().chain(self.preferences.iter().cloned()).collect()
    }

    /// What a release must have, with what the library's type settings add.
    pub fn release_required(&self) -> Vec<String> {
        let dub = (self.kind == "anime" && self.type_settings.dual_audio == "require").then(|| DUAL_AUDIO.to_string());
        dub.into_iter().chain(self.required.iter().cloned()).collect()
    }

    /// Whether AniDB is asked about the files of this library.
    pub fn uses_anidb(&self) -> bool {
        self.kind == "anime" && self.type_settings.anidb
    }
}

/// What a person may choose when a library is made, beside its name, kind, quality and whether
/// files are kept. Whatever is left out takes the usual value for the kind.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryOptions {
    /// The folder inside the media folder, such as `Kids/Movies`. Left out: named after the library.
    pub folder: Option<String>,
    /// Episodes kept ahead in a just-in-time library. Left out: the number set for all.
    pub keep_ahead: Option<i64>,
    /// Episodes go in "Season 01" folders. Left out: yes.
    pub season_folders: Option<bool>,
    /// Just-in-time works a season at a time. Left out: no.
    pub by_season: Option<bool>,
    /// New titles of this kind go here when no library is named.
    pub make_default: bool,
    /// The settings only this type of library has. Left out: the defaults.
    pub type_settings: Option<TypeSettings>,
}

/// A folder for a library, as a person typed it: one or more folder names with `/` between,
/// inside the media folder. An address that leaves the media folder is refused.
pub fn library_folder(typed: &str) -> CatalogResult<String> {
    let invalid = |why: &str| CatalogError::Invalid(format!("The folder cannot be used: {why}"));
    let typed = typed.trim().replace('\\', "/");
    if typed.starts_with('/') || typed.chars().nth(1) == Some(':') {
        return Err(invalid("give a folder inside the media folder, such as Kids/Movies, not a full path."));
    }
    let mut parts = Vec::new();
    for part in typed.split('/').map(str::trim).filter(|part| !part.is_empty()) {
        if part == "." || part == ".." {
            return Err(invalid("it must stay inside the media folder."));
        }
        if part.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c)) || part.ends_with('.') {
            return Err(invalid("a folder name cannot have < > : \" | ? * in it or end with a dot."));
        }
        parts.push(part);
    }
    if parts.first().is_some_and(|first| first.eq_ignore_ascii_case("downloads")) {
        return Err(invalid("downloads is where unfinished downloads are kept."));
    }
    let folder = parts.join("/");
    if folder.is_empty() || folder.chars().count() > 200 {
        return Err(invalid("give 1 to 200 characters."));
    }
    Ok(folder)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleSummary {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub year: Option<i64>,
    pub poster_path: Option<String>,
    pub library_id: Option<i64>,
    /// For a movie, the state of its one item. For a series, the state that best
    /// describes it: downloading, then wanted, then on disk, then the rest.
    pub state: Option<String>,
    /// Episodes on disk and episodes in all (season 0 left out). Zero for a movie.
    pub episodes_on_disk: i64,
    pub episode_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: i64,
    pub kind: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub name: Option<String>,
    pub air_date: Option<String>,
    pub state: String,
    pub state_changed_at: i64,
    pub state_detail: Option<String>,
    /// For an album: its release group at MusicBrainz.
    pub external_id: Option<String>,
    /// The season and number the episode has in the ordering releases and other sites use,
    /// when that differs from TMDB's: a series TMDB lists as one long season.
    pub alt_season: Option<i64>,
    pub alt_episode: Option<i64>,
    /// Why the item's file cannot be played, when reading it failed: a broken or incomplete file.
    pub unplayable: Option<String>,
}

impl Item {
    /// Whether the episode has aired, judged by its air date (`YYYY-MM-DD`) against today in UTC.
    /// An item without a date has not aired, except a movie, which has no air schedule here.
    pub fn has_aired(&self, today: &str) -> bool {
        match (&self.air_date, self.kind.as_str()) {
            (Some(date), _) => date.as_str() <= today,
            (None, "movie") => true,
            (None, _) => false,
        }
    }
}

/// A series as AniDB has it, for an anime that no other source knows.
#[derive(Debug, Clone, Default)]
pub struct AnidbSeries {
    pub aid: i64,
    pub year: Option<i64>,
    pub romaji: String,
    pub english: String,
    /// Seconds since 1970 of the first and the last airing. 0 when not known.
    pub aired_at: i64,
    pub ended_at: i64,
    /// The file name of its picture at AniDB.
    pub picture: String,
    /// Every name it goes by: releases are matched against them.
    pub names: Vec<String>,
    pub episodes: Vec<AnidbEpisode>,
}

#[derive(Debug, Clone, Default)]
pub struct AnidbEpisode {
    pub number: i64,
    pub name: String,
    pub minutes: i64,
    pub aired_at: i64,
}

/// Today's date in UTC as `YYYY-MM-DD`.
pub fn today() -> String {
    date_at(now())
}

/// The date of a moment (seconds since 1970) in UTC, as `YYYY-MM-DD`.
pub fn date_at(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaFile {
    pub id: i64,
    pub item_id: i64,
    pub path: String,
    pub size_bytes: i64,
    pub quality: Option<String>,
    pub release_name: Option<String>,
    pub added_at: i64,
    pub deleted_at: Option<i64>,
    /// The release group, as AniDB names it. Set for anime files AniDB knows.
    pub anidb_group: Option<String>,
    /// The episode number at AniDB: "12", or "S1" for a special.
    pub anidb_episode: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleDetail {
    pub id: i64,
    pub kind: String,
    pub library_id: Option<i64>,
    pub name: String,
    pub original_name: Option<String>,
    /// The language the title was made in, as a code such as `en`, when it is known.
    pub original_language: Option<String>,
    pub year: Option<i64>,
    pub overview: Option<String>,
    pub status: Option<String>,
    pub runtime_minutes: Option<i64>,
    pub release_date: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    /// `keep` or `jit`: the title's own choice, else its library's.
    pub retention: String,
    /// The title's own choice, when it has one. `None` follows the library.
    pub own_retention: Option<String>,
    /// The quality profile it is searched by: its own, else its library's.
    pub quality_profile_id: Option<i64>,
    /// Its own quality profile, when it has one. `None` follows the library.
    pub own_quality_profile_id: Option<i64>,
    pub external_ids: std::collections::BTreeMap<String, String>,
    /// Other names the title goes by, for matching release names.
    pub aliases: Vec<String>,
    /// What this title prefers in a release, best first. It comes before its library's list.
    pub preferences: Vec<String>,
    /// What a release of this title must have, on top of what its library requires.
    pub required: Vec<String>,
    /// Words a release must not have: one that has any of them is not taken.
    pub forbidden: Vec<String>,
    pub items: Vec<Item>,
    pub files: Vec<MediaFile>,
}

#[derive(Clone)]
pub struct Catalog {
    db: Db,
    settings: Settings,
    /// Where library folders live when no media folder is set.
    default_root: PathBuf,
    /// A media folder given at start. It wins over the setting.
    fixed_root: Option<PathBuf>,
    tmdb: Tmdb,
    musicbrainz: musicbrainz::MusicBrainz,
}

impl Catalog {
    pub fn new(db: Db, settings: Settings, data_dir: &Path) -> Self {
        let tmdb = Tmdb::new(settings.clone(), data_dir.join("cache").join("images"));
        Self {
            db,
            settings,
            default_root: data_dir.join("libraries"),
            fixed_root: None,
            tmdb,
            musicbrainz: musicbrainz::MusicBrainz::new(),
        }
    }

    /// Where library folders live when no media folder is given at start or set in the app.
    pub fn with_default_libraries_root(mut self, root: PathBuf) -> Self {
        self.default_root = root;
        self
    }

    /// Keep library folders in `root` and not under the data folder.
    pub fn with_libraries_root(mut self, root: PathBuf) -> Self {
        self.fixed_root = Some(root);
        self
    }

    /// Use other TMDB addresses. For tests.
    pub fn with_tmdb(mut self, tmdb: Tmdb) -> Self {
        self.tmdb = tmdb;
        self
    }

    pub fn musicbrainz(&self) -> &musicbrainz::MusicBrainz {
        &self.musicbrainz
    }

    pub fn with_musicbrainz(mut self, musicbrainz: musicbrainz::MusicBrainz) -> Self {
        self.musicbrainz = musicbrainz;
        self
    }

    /// Add an artist from MusicBrainz with the artist's albums, or bring the albums up to date
    /// when the artist is in the catalogue already. An album is an item; nothing is requested.
    pub async fn add_artist(&self, mbid: &str, library_id: i64) -> CatalogResult<TitleDetail> {
        let library = self.library(library_id)?;
        if library.kind != "music" {
            return Err(CatalogError::Invalid(format!("{} is not a music library.", library.name)));
        }
        let artist = self.musicbrainz.artist(mbid).await?;
        // A music library can list other kinds of albums than the rest.
        let album_kinds =
            library.type_settings.album_kinds.clone().unwrap_or_else(|| self.settings.get_text("music.album_kinds"));
        let albums = self.musicbrainz.albums(mbid, &album_kinds).await?;
        let id = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT title_id FROM external_id WHERE source = 'musicbrainz_artist' AND value = ?1",
                    [mbid],
                    |r| r.get(0),
                )
                .optional()?;
            let t = now();
            let id = match existing {
                Some(id) => {
                    tx.execute("UPDATE title SET refreshed_at = ?1 WHERE id = ?2", params![t, id])?;
                    id
                }
                None => {
                    tx.execute(
                        "INSERT INTO title (kind, library_id, name, sort_name, year, overview, status, added_at, refreshed_at)
                         VALUES ('artist', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                        params![
                            library_id,
                            artist.name,
                            sort_name(&artist.name),
                            artist.year(),
                            artist.disambiguation,
                            artist.life_span.as_ref().and_then(|l| l.ended).map(|ended| if ended { "Ended" } else { "Active" }),
                            t
                        ],
                    )?;
                    let id = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO external_id (title_id, source, value) VALUES (?1, 'musicbrainz_artist', ?2)",
                        params![id, mbid],
                    )?;
                    id
                }
            };
            for album in &albums {
                // An album that is known keeps its state; its name and date follow MusicBrainz.
                tx.execute(
                    "INSERT INTO item (title_id, kind, name, air_date, state, state_changed_at, external_id)
                     VALUES (?1, 'album', ?2, ?3, 'not_on_disk', ?4, ?5)
                     ON CONFLICT(title_id, external_id) WHERE kind = 'album'
                     DO UPDATE SET name = excluded.name, air_date = excluded.air_date",
                    params![id, album.title, album.first_release_date, t, album.id],
                )?;
            }
            // Drop unrequested `not_on_disk` albums whose kind is no longer included in `album_kinds`.
            let kept: std::collections::HashSet<&str> = albums.iter().map(|a| a.id.as_str()).collect();
            let old_unselected: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT i.id, i.external_id FROM item i
                      WHERE i.title_id = ?1 AND i.kind = 'album' AND i.state = 'not_on_disk' AND i.external_id IS NOT NULL
                        AND NOT EXISTS (SELECT 1 FROM media_file f WHERE f.item_id = i.id AND f.deleted_at IS NULL)
                        AND NOT EXISTS (SELECT 1 FROM request_item ri WHERE ri.item_id = i.id)",
                )?;
                stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
            };
            for (item_id, ext_id) in old_unselected {
                if !kept.contains(ext_id.as_str()) {
                    tx.execute("DELETE FROM item WHERE id = ?1", [item_id])?;
                }
            }
            tx.commit()?;
            id
        };
        self.title(id)
    }

    /// How many tracks each edition of an album has, by the album's id at MusicBrainz.
    pub async fn album_track_counts(&self, release_group: &str) -> CatalogResult<Vec<usize>> {
        self.musicbrainz.track_counts(release_group).await
    }

    pub fn tmdb(&self) -> &Tmdb {
        &self.tmdb
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    // ----- quality profiles -------------------------------------------------

    pub fn quality_profiles(&self) -> CatalogResult<Vec<QualityProfile>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT p.id, p.name, p.qualities, p.cutoff, p.upgrades_allowed, p.min_format_score, p.format_scores,
                    (SELECT count(*) FROM library l WHERE l.quality_profile_id = p.id), p.built_in,
                    (SELECT count(*) FROM title t WHERE t.quality_profile_id = p.id)
             FROM quality_profile p
             ORDER BY p.built_in DESC,
                      CASE p.name WHEN 'Any' THEN 0 WHEN '4K' THEN 1 WHEN '1080p' THEN 2 WHEN '720p' THEN 3 ELSE 4 END,
                      p.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(QualityProfile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    qualities: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                    cutoff: r.get(3)?,
                    upgrades_allowed: r.get(4)?,
                    min_format_score: r.get(5)?,
                    format_scores: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
                    library_count: r.get(7)?,
                    built_in: r.get(8)?,
                    title_count: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn check_profile(input: &QualityProfileInput) -> CatalogResult<()> {
        let invalid = |m: String| Err(CatalogError::Invalid(m));
        if input.name.trim().is_empty() || input.name.chars().count() > 64 {
            return invalid("The profile name must be 1 to 64 characters.".into());
        }
        if input.qualities.is_empty() {
            return invalid("A profile needs at least one quality.".into());
        }
        let mut seen = std::collections::HashSet::new();
        for quality in &input.qualities {
            if !KNOWN_QUALITIES.contains(&quality.as_str()) {
                return invalid(format!("{quality} is not a quality AlphaReign knows."));
            }
            if !seen.insert(quality) {
                return invalid(format!("{quality} is in the profile twice."));
            }
        }
        if let Some(cutoff) = &input.cutoff
            && !input.qualities.contains(cutoff)
        {
            return invalid(format!("The cutoff {cutoff} is not one of the profile's qualities."));
        }
        if !(-100_000..=100_000).contains(&input.min_format_score)
            || input.format_scores.values().any(|score| !(-100_000..=100_000).contains(score))
        {
            return invalid("Scores must be between -100000 and 100000.".into());
        }
        Ok(())
    }

    /// Create a profile, or change the one with `id`.
    pub fn save_quality_profile(&self, id: Option<i64>, input: &QualityProfileInput) -> CatalogResult<QualityProfile> {
        Self::check_profile(input)?;
        let name = input.name.trim();
        let saved = {
            let conn = self.db.write();
            let clash: i64 = conn.query_row(
                "SELECT count(*) FROM quality_profile WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                params![name, id.unwrap_or(0)],
                |r| r.get(0),
            )?;
            if clash > 0 {
                return Err(CatalogError::Invalid("A profile with that name already exists.".into()));
            }
            let qualities = serde_json::to_string(&input.qualities).unwrap_or_else(|_| "[]".into());
            let scores = serde_json::to_string(&input.format_scores).unwrap_or_else(|_| "{}".into());
            match id {
                Some(id) => {
                    let changed = conn.execute(
                        "UPDATE quality_profile SET name = ?1, qualities = ?2, cutoff = ?3, upgrades_allowed = ?4,
                                min_format_score = ?5, format_scores = ?6 WHERE id = ?7",
                        params![
                            name,
                            qualities,
                            input.cutoff,
                            input.upgrades_allowed,
                            input.min_format_score,
                            scores,
                            id
                        ],
                    )?;
                    if changed == 0 {
                        return Err(CatalogError::NotFound("The quality profile"));
                    }
                    id
                }
                None => {
                    conn.execute(
                        "INSERT INTO quality_profile (name, qualities, cutoff, upgrades_allowed, min_format_score, format_scores, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![name, qualities, input.cutoff, input.upgrades_allowed, input.min_format_score, scores, now()],
                    )?;
                    conn.last_insert_rowid()
                }
            }
        };
        self.quality_profile(saved)
    }

    /// Remove a profile that no library uses.
    pub fn delete_quality_profile(&self, id: i64) -> CatalogResult<()> {
        let profile = self.quality_profile(id)?;
        if profile.library_count > 0 {
            return Err(CatalogError::Invalid(format!(
                "{} is used by {} {}. Give them another profile first.",
                profile.name,
                profile.library_count,
                if profile.library_count == 1 { "library" } else { "libraries" }
            )));
        }
        if profile.title_count > 0 {
            return Err(CatalogError::Invalid(format!(
                "{} is the own profile of {} {}. Set {} back to “As the library” or give {} another profile first.",
                profile.name,
                profile.title_count,
                if profile.title_count == 1 { "title" } else { "titles" },
                if profile.title_count == 1 { "it" } else { "them" },
                if profile.title_count == 1 { "it" } else { "them" },
            )));
        }
        self.db.write().execute("DELETE FROM quality_profile WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The quality profile a title is searched and judged by: its own when it has one, else its
    /// library's. A title on its library's follows a change of the library or its profile.
    pub fn effective_quality_profile(&self, title_id: i64) -> CatalogResult<QualityProfile> {
        let id: Option<i64> = self
            .db
            .read()?
            .query_row(
                "SELECT coalesce(t.quality_profile_id, l.quality_profile_id)
                   FROM title t LEFT JOIN library l ON l.id = t.library_id WHERE t.id = ?1",
                [title_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(CatalogError::NotFound("The title"))?;
        self.quality_profile(id.ok_or(CatalogError::NotFound("The title's library"))?)
    }

    /// Give a title its own quality profile, or `None` to follow its library's again.
    pub fn set_title_quality_profile(&self, id: i64, profile_id: Option<i64>) -> CatalogResult<()> {
        self.title(id)?;
        if let Some(profile_id) = profile_id {
            self.quality_profile(profile_id)?;
        }
        self.db.write().execute("UPDATE title SET quality_profile_id = ?1 WHERE id = ?2", params![profile_id, id])?;
        Ok(())
    }

    pub fn quality_profile(&self, id: i64) -> CatalogResult<QualityProfile> {
        self.quality_profiles()?.into_iter().find(|p| p.id == id).ok_or(CatalogError::NotFound("The quality profile"))
    }

    // ----- libraries --------------------------------------------------------

    pub fn libraries(&self) -> CatalogResult<Vec<Library>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT l.id, l.name, l.kind, l.folder, l.retention, l.keep_ahead, l.quality_profile_id,
                    (SELECT count(*) FROM title t WHERE t.library_id = l.id), l.preferences, l.same_group,
                    l.required, l.season_folders, l.indexers, l.indexers_only, l.by_season, l.convert, l.forbidden, l.subtitle_languages,
                    l.is_default, l.type_settings
             FROM library l
             ORDER BY l.position IS NULL, l.position,
                      CASE l.kind WHEN 'movie' THEN 0 WHEN 'series' THEN 1 WHEN 'anime' THEN 2 ELSE 3 END,
                      l.name COLLATE NOCASE",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Library {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    folder: r.get(3)?,
                    retention: r.get(4)?,
                    keep_ahead: r.get(5)?,
                    quality_profile_id: r.get(6)?,
                    title_count: r.get(7)?,
                    preferences: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
                    same_group: r.get(9)?,
                    required: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
                    forbidden: serde_json::from_str(&r.get::<_, String>(16)?).unwrap_or_default(),
                    season_folders: r.get(11)?,
                    indexers: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
                    indexers_only: r.get(13)?,
                    by_season: r.get(14)?,
                    convert: r.get::<_, Option<String>>(15)?.and_then(|json| serde_json::from_str(&json).ok()),
                    subtitle_languages: r.get(17)?,
                    is_default: r.get(18)?,
                    type_settings: serde_json::from_str(&r.get::<_, String>(19)?).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn library(&self, id: i64) -> CatalogResult<Library> {
        self.libraries()?.into_iter().find(|l| l.id == id).ok_or(CatalogError::NotFound("The library"))
    }

    /// The folder that holds the library folders: the media folder given at start, else the
    /// one set in the app, else the default one.
    pub fn libraries_root(&self) -> PathBuf {
        if let Some(fixed) = &self.fixed_root {
            return fixed.clone();
        }
        let set = self.settings.get_text("storage.media_dir");
        if set.trim().is_empty() { self.default_root.clone() } else { PathBuf::from(set.trim()) }
    }

    /// True when the media folder was given at start and cannot be changed in the app.
    pub fn media_folder_is_fixed(&self) -> bool {
        self.fixed_root.is_some()
    }

    /// Absolute folder of a library on disk.
    pub fn library_path(&self, library: &Library) -> PathBuf {
        self.libraries_root().join(&library.folder)
    }

    /// Create a library with the usual settings of its kind, in a folder named after it.
    pub fn create_library(
        &self,
        name: &str,
        kind: &str,
        retention: &str,
        quality_profile_id: i64,
    ) -> CatalogResult<Library> {
        self.create_library_with(name, kind, retention, quality_profile_id, &LibraryOptions::default())
    }

    /// Create a library and its folder in the media folder, with the settings the person chose.
    pub fn create_library_with(
        &self,
        name: &str,
        kind: &str,
        retention: &str,
        quality_profile_id: i64,
        options: &LibraryOptions,
    ) -> CatalogResult<Library> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(CatalogError::Invalid("The library name must be 1 to 64 characters.".into()));
        }
        if !["movie", "series", "anime", "music"].contains(&kind) {
            return Err(CatalogError::Invalid("The library kind must be movie, series, anime or music.".into()));
        }
        self.check_retention(kind, retention)?;
        self.quality_profile(quality_profile_id)?;

        if options.keep_ahead.is_some_and(|n| !(1..=50).contains(&n)) {
            return Err(CatalogError::Invalid("Keep ahead must be 1 to 50.".into()));
        }
        let episodes = matches!(kind, "series" | "anime");
        if options.by_season == Some(true) && !episodes {
            return Err(CatalogError::Invalid("Only a series or anime library can work a season at a time.".into()));
        }
        let type_settings = options.type_settings.clone().unwrap_or_default().for_kind(kind)?;
        let inside = ar_db::media::inside(&self.db)?;
        let folder = match options.folder.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
            Some(chosen) => library_folder(chosen)?,
            None => folder_name(name),
        };
        if folder.is_empty() {
            return Err(CatalogError::Invalid("The library name needs at least one letter or digit.".into()));
        }
        if ar_db::media::is_of_downloads(&folder, inside.as_deref()) {
            return Err(CatalogError::Invalid(
                "The folder cannot be used: downloads is where unfinished downloads are kept.".into(),
            ));
        }
        // Beside the others, when the media folder is mounted one folder higher than it was.
        let folder = match inside {
            Some(inside) if options.folder.as_deref().is_none_or(|typed| typed.trim().is_empty()) => {
                format!("{inside}/{folder}")
            }
            _ => folder,
        };
        for other in self.libraries()? {
            if other.name.eq_ignore_ascii_case(name) {
                return Err(CatalogError::Invalid("A library with that name already exists.".into()));
            }
            // A library inside another one would have its files found twice.
            let (mine, theirs) = (format!("{}/", folder.to_lowercase()), format!("{}/", other.folder.to_lowercase()));
            if mine.starts_with(&theirs) || theirs.starts_with(&mine) {
                return Err(CatalogError::Invalid(format!(
                    "The folder {folder} is the folder of the library {}, or lies inside it or around it. Choose another folder.",
                    other.name
                )));
            }
        }
        std::fs::create_dir_all(self.libraries_root().join(&folder))?;
        let id = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO library (name, kind, folder, retention, quality_profile_id, created_at, same_group, is_default)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NOT EXISTS (SELECT 1 FROM library WHERE kind = ?2))",
                // Anime groups release a whole season in one style, so an anime library keeps to one group.
                // The first library of a kind is where requests of that kind go.
                params![name, kind, folder, retention, quality_profile_id, now(), kind == "anime"],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute(
                "UPDATE library SET type_settings = ?1 WHERE id = ?2",
                params![serde_json::to_string(&type_settings).unwrap_or_else(|_| "{}".into()), id],
            )?;
            if let Some(season_folders) = options.season_folders.filter(|_| episodes) {
                tx.execute("UPDATE library SET season_folders = ?1 WHERE id = ?2", params![season_folders, id])?;
            }
            if let Some(by_season) = options.by_season {
                tx.execute("UPDATE library SET by_season = ?1 WHERE id = ?2", params![by_season, id])?;
            }
            if options.keep_ahead.is_some() {
                tx.execute("UPDATE library SET keep_ahead = ?1 WHERE id = ?2", params![options.keep_ahead, id])?;
            }
            tx.commit()?;
            id
        };
        if options.make_default {
            self.set_default_library(id)?;
        }
        self.library(id)
    }

    /// Save the settings only this type of library has.
    pub fn set_type_settings(&self, id: i64, settings: &TypeSettings) -> CatalogResult<Library> {
        let library = self.library(id)?;
        let kept = settings.for_kind(&library.kind)?;
        self.db.write().execute(
            "UPDATE library SET type_settings = ?1 WHERE id = ?2",
            params![serde_json::to_string(&kept).unwrap_or_else(|_| "{}".into()), id],
        )?;
        self.library(id)
    }

    /// Give a library another name. Its folder stays where it is.
    pub fn rename_library(&self, id: i64, name: &str) -> CatalogResult<Library> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(CatalogError::Invalid("The library name must be 1 to 64 characters.".into()));
        }
        if self.libraries()?.iter().any(|other| other.id != id && other.name.eq_ignore_ascii_case(name)) {
            return Err(CatalogError::Invalid("A library with that name already exists.".into()));
        }
        self.library(id)?;
        self.db.write().execute("UPDATE library SET name = ?1 WHERE id = ?2", params![name, id])?;
        self.library(id)
    }

    pub fn update_library(
        &self,
        id: i64,
        retention: &str,
        keep_ahead: Option<i64>,
        quality_profile_id: i64,
    ) -> CatalogResult<Library> {
        let library = self.library(id)?;
        self.check_retention(&library.kind, retention)?;
        self.quality_profile(quality_profile_id)?;
        if keep_ahead.is_some_and(|n| !(1..=50).contains(&n)) {
            return Err(CatalogError::Invalid("Keep ahead must be 1 to 50.".into()));
        }
        self.db.write().execute(
            "UPDATE library SET retention = ?1, keep_ahead = ?2, quality_profile_id = ?3 WHERE id = ?4",
            params![retention, keep_ahead, quality_profile_id, id],
        )?;
        self.library(id)
    }

    /// Give a library subtitle languages of its own ("en, nl"), or `None` to take the setting for all.
    pub fn set_subtitle_languages(&self, id: i64, languages: Option<&str>) -> CatalogResult<Library> {
        self.library(id)?;
        let languages = languages.map(str::trim).filter(|text| !text.is_empty());
        if languages.is_some_and(|text| text.len() > 100) {
            return Err(CatalogError::Invalid("That is too long for a list of languages.".into()));
        }
        self.db.write().execute("UPDATE library SET subtitle_languages = ?1 WHERE id = ?2", params![languages, id])?;
        self.library(id)
    }

    /// Set the words a release must not have, for a library (`title` false) or for one title.
    pub fn set_forbidden(&self, title: bool, id: i64, forbidden: &[String]) -> CatalogResult<()> {
        let forbidden = clean_entries(forbidden, MAX_REQUIREMENTS, "word")?;
        let table = if title { "title" } else { "library" };
        let changed = self
            .db
            .write()
            .execute(&format!("UPDATE {table} SET forbidden = ?1 WHERE id = ?2"), params![to_json(&forbidden), id])?;
        if changed == 0 {
            return Err(CatalogError::NotFound(if title { "The title" } else { "The library" }));
        }
        Ok(())
    }

    /// Set what a library prefers in a release (in order, best first) and what it requires.
    pub fn set_release_preferences(
        &self,
        id: i64,
        preferences: &[String],
        required: &[String],
        same_group: bool,
    ) -> CatalogResult<Library> {
        self.library(id)?;
        let preferences = clean_entries(preferences, MAX_LIBRARY_PREFERENCES, "preference")?;
        let required = clean_entries(required, MAX_REQUIREMENTS, "requirement")?;
        self.db.write().execute(
            "UPDATE library SET preferences = ?1, required = ?2, same_group = ?3 WHERE id = ?4",
            params![to_json(&preferences), to_json(&required), same_group, id],
        )?;
        self.library(id)
    }

    /// Choose for one title whether its files are kept (`keep`) or removed after watching (`jit`).
    /// `None` goes back to what its library does.
    pub fn set_title_retention(&self, id: i64, retention: Option<&str>) -> CatalogResult<()> {
        let title = self.title(id)?;
        if let Some(retention) = retention {
            // An artist's albums are always kept, as a music library's are.
            let kind = if title.kind == "artist" { "music" } else { title.kind.as_str() };
            self.check_retention(kind, retention)?;
        }
        self.db.write().execute("UPDATE title SET retention = ?1 WHERE id = ?2", params![retention, id])?;
        Ok(())
    }

    /// Choose whether a library puts episodes in season folders. Files already there stay where they are.
    pub fn set_season_folders(&self, id: i64, season_folders: bool) -> CatalogResult<Library> {
        self.library(id)?;
        self.db.write().execute("UPDATE library SET season_folders = ?1 WHERE id = ?2", params![season_folders, id])?;
        self.library(id)
    }

    /// Set how a library converts the videos that come in. `None` turns conversion off.
    pub fn set_conversion(&self, id: i64, convert: Option<&Conversion>) -> CatalogResult<Library> {
        let library = self.library(id)?;
        if library.kind == "music" {
            return Err(CatalogError::Invalid("A music library has no videos to convert.".into()));
        }
        if let Some(convert) = convert {
            convert.check().map_err(CatalogError::Invalid)?;
        }
        let json = convert.map(|c| serde_json::to_string(c).unwrap_or_default());
        let conn = self.db.write();
        if library.convert.is_none() && convert.is_some() {
            // Conversion is for what comes in from now on: the files that are here stay as they are.
            conn.execute(
                "UPDATE media_file SET converted_at = ?1 WHERE library_id = ?2 AND converted_at IS NULL",
                params![now(), id],
            )?;
        }
        conn.execute("UPDATE library SET convert = ?1 WHERE id = ?2", params![json, id])?;
        drop(conn);
        self.library(id)
    }

    /// Choose whether a just-in-time library works a season at a time.
    pub fn set_by_season(&self, id: i64, by_season: bool) -> CatalogResult<Library> {
        let library = self.library(id)?;
        if by_season && !matches!(library.kind.as_str(), "series" | "anime") {
            return Err(CatalogError::Invalid("Only a series or anime library has seasons.".into()));
        }
        self.db.write().execute("UPDATE library SET by_season = ?1 WHERE id = ?2", params![by_season, id])?;
        self.library(id)
    }

    /// Set the indexers a library prefers, best first, and whether it searches only those.
    pub fn set_library_indexers(&self, id: i64, indexers: &[i64], only: bool) -> CatalogResult<Library> {
        self.library(id)?;
        let mut clean: Vec<i64> = Vec::new();
        for indexer in indexers {
            let known: bool =
                self.db
                    .read()?
                    .query_row("SELECT EXISTS(SELECT 1 FROM indexer WHERE id = ?1)", [indexer], |r| r.get(0))?;
            if !known {
                return Err(CatalogError::Invalid("One of the indexers does not exist any more.".into()));
            }
            if !clean.contains(indexer) {
                clean.push(*indexer);
            }
        }
        if only && clean.is_empty() {
            return Err(CatalogError::Invalid("Choose at least one indexer before you search only those.".into()));
        }
        self.db.write().execute(
            "UPDATE library SET indexers = ?1, indexers_only = ?2 WHERE id = ?3",
            params![serde_json::to_string(&clean).unwrap_or_else(|_| "[]".into()), only, id],
        )?;
        self.library(id)
    }

    /// Set what one title prefers and requires of a release, on top of its library's lists.
    pub fn set_title_preferences(&self, id: i64, preferences: &[String], required: &[String]) -> CatalogResult<()> {
        let preferences = clean_entries(preferences, MAX_TITLE_PREFERENCES, "preference")?;
        let required = clean_entries(required, MAX_REQUIREMENTS, "requirement")?;
        let changed = self.db.write().execute(
            "UPDATE title SET preferences = ?1, required = ?2 WHERE id = ?3",
            params![to_json(&preferences), to_json(&required), id],
        )?;
        if changed == 0 {
            return Err(CatalogError::NotFound("The title"));
        }
        Ok(())
    }

    /// Remove a library that holds no titles. Its folder is left on disk.
    pub fn delete_library(&self, id: i64) -> CatalogResult<()> {
        let library = self.library(id)?;
        if library.title_count > 0 {
            return Err(CatalogError::Invalid(format!(
                "{} still holds {} titles. Move or remove them first.",
                library.name, library.title_count
            )));
        }
        let conn = self.db.write();
        conn.execute("DELETE FROM library WHERE id = ?1", [id])?;
        // Another library of the kind takes over as the default: the one made first.
        if library.is_default {
            conn.execute(
                "UPDATE library SET is_default = 1 WHERE id = (SELECT min(id) FROM library WHERE kind = ?1)",
                [&library.kind],
            )?;
        }
        Ok(())
    }

    /// Make a library the one that requests of its kind go to when they name no library.
    pub fn set_default_library(&self, id: i64) -> CatalogResult<Library> {
        let library = self.library(id)?;
        {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute("UPDATE library SET is_default = 0 WHERE kind = ?1", [&library.kind])?;
            tx.execute("UPDATE library SET is_default = 1 WHERE id = ?1", [id])?;
            tx.commit()?;
        }
        self.library(id)
    }

    /// The library a new title of this kind goes in when none is named: `movie`, `series`,
    /// `anime` or `music`.
    pub fn default_library(&self, kind: &str) -> CatalogResult<Option<Library>> {
        let fitting: Vec<Library> = self.libraries()?.into_iter().filter(|l| l.kind == kind).collect();
        Ok(fitting.iter().find(|l| l.is_default).or(fitting.first()).cloned())
    }

    /// Whether a title of this kind (`movie`, `series`, `artist`) can live in a library of that
    /// kind. A series can be in a series library or an anime library.
    pub fn library_fits(title_kind: &str, library_kind: &str) -> bool {
        matches!((title_kind, library_kind), ("movie", "movie") | ("series", "series" | "anime") | ("artist", "music"))
    }

    fn check_retention(&self, kind: &str, retention: &str) -> CatalogResult<()> {
        match retention {
            "keep" => Ok(()),
            "jit" if kind == "music" => Err(CatalogError::Invalid("Music libraries always keep their files.".into())),
            "jit" if !self.settings.get_bool("jit.enabled") => Err(CatalogError::Invalid(
                "Just-in-time is switched off. Turn it on in Settings before using it for a library.".into(),
            )),
            "jit" => Ok(()),
            _ => Err(CatalogError::Invalid("Retention must be keep or jit.".into())),
        }
    }

    // ----- titles -----------------------------------------------------------

    pub fn titles(&self, kind: Option<&str>) -> CatalogResult<Vec<TitleSummary>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT t.id, t.kind, t.name, t.year, t.poster_path, t.library_id,
                    (SELECT i.state FROM item i WHERE i.title_id = t.id
                     ORDER BY CASE i.state WHEN 'downloading' THEN 0 WHEN 'wanted' THEN 1 WHEN 'on_disk' THEN 2
                                           WHEN 'watched' THEN 3 WHEN 'unavailable' THEN 4 WHEN 'deleted' THEN 5 ELSE 6 END
                     LIMIT 1),
                    (SELECT count(*) FROM item i WHERE i.title_id = t.id AND i.kind = 'episode'
                       AND i.season_number > 0 AND i.state IN ('on_disk', 'watched')),
                    (SELECT count(*) FROM item i WHERE i.title_id = t.id AND i.kind = 'episode' AND i.season_number > 0)
             FROM title t WHERE (?1 IS NULL OR t.kind = ?1) ORDER BY t.sort_name",
        )?;
        let rows = stmt
            .query_map([kind], |r| {
                Ok(TitleSummary {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    name: r.get(2)?,
                    year: r.get(3)?,
                    poster_path: r.get(4)?,
                    library_id: r.get(5)?,
                    state: r.get(6)?,
                    episodes_on_disk: r.get(7)?,
                    episode_count: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The state a list shows for a title: the same as in `titles`, read for one title only.
    pub fn title_state(&self, id: i64) -> CatalogResult<Option<String>> {
        Ok(self
            .db
            .read()?
            .query_row(
                "SELECT i.state FROM item i WHERE i.title_id = ?1
             ORDER BY CASE i.state WHEN 'downloading' THEN 0 WHEN 'wanted' THEN 1 WHEN 'on_disk' THEN 2
                                   WHEN 'watched' THEN 3 WHEN 'unavailable' THEN 4 WHEN 'deleted' THEN 5 ELSE 6 END
             LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The catalogue title for an id at a metadata source, if there is one.
    pub fn title_id_for(&self, source: &str, value: &str) -> CatalogResult<Option<i64>> {
        Ok(self
            .db
            .read()?
            .query_row(
                "SELECT title_id FROM external_id WHERE source = ?1 AND value = ?2",
                params![source, value],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn title(&self, id: i64) -> CatalogResult<TitleDetail> {
        let conn = self.db.read()?;
        let mut detail = conn
            .query_row(
                "SELECT t.id, t.kind, t.library_id, t.name, t.original_name, t.year, t.overview, t.status,
                        t.runtime_minutes, t.release_date, t.poster_path, t.backdrop_path,
                        coalesce(t.retention, l.retention, 'keep'), t.preferences, t.required, t.retention, t.forbidden,
                        t.original_language, coalesce(t.quality_profile_id, l.quality_profile_id), t.quality_profile_id
                 FROM title t LEFT JOIN library l ON l.id = t.library_id WHERE t.id = ?1",
                [id],
                |r| {
                    Ok(TitleDetail {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        library_id: r.get(2)?,
                        name: r.get(3)?,
                        original_name: r.get(4)?,
                        original_language: r.get(17)?,
                        year: r.get(5)?,
                        overview: r.get(6)?,
                        status: r.get(7)?,
                        runtime_minutes: r.get(8)?,
                        release_date: r.get(9)?,
                        poster_path: r.get(10)?,
                        backdrop_path: r.get(11)?,
                        retention: r.get(12)?,
                        own_retention: r.get(15)?,
                        quality_profile_id: r.get(18)?,
                        own_quality_profile_id: r.get(19)?,
                        external_ids: Default::default(),
                        aliases: Vec::new(),
                        preferences: serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or_default(),
                        required: serde_json::from_str(&r.get::<_, String>(14)?).unwrap_or_default(),
                        forbidden: serde_json::from_str(&r.get::<_, String>(16)?).unwrap_or_default(),
                        items: vec![],
                        files: vec![],
                    })
                },
            )
            .optional()?
            .ok_or(CatalogError::NotFound("The title"))?;

        let mut stmt = conn.prepare("SELECT name FROM title_alias WHERE title_id = ?1 ORDER BY name")?;
        detail.aliases = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;

        let mut stmt = conn.prepare("SELECT source, value FROM external_id WHERE title_id = ?1")?;
        detail.external_ids = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;

        let mut stmt = conn.prepare(
            "SELECT id, kind, season_number, episode_number, name, air_date, state, state_changed_at, state_detail,
                    external_id, alt_season, alt_episode,
                    (SELECT coalesce(m.error, 'it cannot be read') FROM media_file f JOIN media_facts m ON m.media_file_id = f.id
                      WHERE f.item_id = item.id AND f.deleted_at IS NULL AND m.facts IS NULL
                      ORDER BY f.id DESC LIMIT 1)
             FROM item WHERE title_id = ?1 ORDER BY season_number, episode_number, air_date, id",
        )?;
        detail.items = stmt
            .query_map([id], |r| {
                Ok(Item {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    season_number: r.get(2)?,
                    episode_number: r.get(3)?,
                    name: r.get(4)?,
                    air_date: r.get(5)?,
                    state: r.get(6)?,
                    state_changed_at: r.get(7)?,
                    state_detail: r.get(8)?,
                    external_id: r.get(9)?,
                    alt_season: r.get(10)?,
                    alt_episode: r.get(11)?,
                    unplayable: r.get(12)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut stmt = conn.prepare(
            "SELECT f.id, f.item_id, f.path, f.size_bytes, f.quality, f.release_name, f.added_at, f.deleted_at,
                    f.anidb_group, f.anidb_episode
             FROM media_file f JOIN item i ON i.id = f.item_id WHERE i.title_id = ?1 ORDER BY f.added_at DESC",
        )?;
        detail.files = stmt
            .query_map([id], |r| {
                Ok(MediaFile {
                    id: r.get(0)?,
                    item_id: r.get(1)?,
                    path: r.get(2)?,
                    size_bytes: r.get(3)?,
                    quality: r.get(4)?,
                    release_name: r.get(5)?,
                    added_at: r.get(6)?,
                    deleted_at: r.get(7)?,
                    anidb_group: r.get(8)?,
                    anidb_episode: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(detail)
    }

    /// Add a movie from TMDB to the catalogue in full. Adding it twice returns the same title.
    pub async fn add_movie(&self, tmdb_id: i64, library_id: i64) -> CatalogResult<TitleDetail> {
        let library = self.library(library_id)?;
        if library.kind != "movie" {
            return Err(CatalogError::Invalid(format!("{} is not a movie library.", library.name)));
        }
        if let Some(existing) = self.title_id_for("tmdb_movie", &tmdb_id.to_string())? {
            return self.title(existing);
        }
        let movie = self.tmdb.movie(tmdb_id).await?;
        let id = self.insert_movie(&movie, library_id)?;
        let _ = self.fetch_details(id).await;
        self.title(id)
    }

    fn insert_movie(&self, movie: &TmdbMovie, library_id: i64) -> CatalogResult<i64> {
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        // Another request may have added it while the metadata was being fetched.
        let existing: Option<i64> = tx
            .query_row(
                "SELECT title_id FROM external_id WHERE source = 'tmdb_movie' AND value = ?1",
                [movie.id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let t = now();
        tx.execute(
            "INSERT INTO title (kind, library_id, name, original_name, sort_name, year, overview, status,
                                runtime_minutes, release_date, poster_path, backdrop_path, added_at, refreshed_at,
                                original_language)
             VALUES ('movie', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13)",
            params![
                library_id,
                movie.title,
                movie.original_title,
                sort_name(&movie.title),
                movie.year(),
                movie.overview,
                movie.status,
                movie.runtime,
                movie.release_date,
                movie.poster_path,
                movie.backdrop_path,
                t,
                movie.original_language
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tmdb_movie', ?2)",
            params![id, movie.id.to_string()],
        )?;
        if let Some(imdb) = movie.imdb_id.as_deref().filter(|s| !s.is_empty()) {
            tx.execute(
                "INSERT OR IGNORE INTO external_id (title_id, source, value) VALUES (?1, 'imdb', ?2)",
                params![id, imdb],
            )?;
        }
        tx.execute(
            "INSERT INTO item (title_id, kind, name, air_date, state, state_changed_at)
             VALUES (?1, 'movie', ?2, ?3, 'not_on_disk', ?4)",
            params![id, movie.title, movie.release_date, t],
        )?;
        tx.commit()?;
        Ok(id)
    }
}

impl Catalog {
    /// Add a series from TMDB with every episode. Adding it twice returns the same title.
    pub async fn add_series(&self, tmdb_id: i64, library_id: i64) -> CatalogResult<TitleDetail> {
        let library = self.library(library_id)?;
        if library.kind != "series" && library.kind != "anime" {
            return Err(CatalogError::Invalid(format!("{} is not a series library.", library.name)));
        }
        if let Some(existing) = self.title_id_for("tmdb_tv", &tmdb_id.to_string())? {
            return self.title(existing);
        }
        let (show, episodes) = self.tmdb.show(tmdb_id).await?;
        let id = self.upsert_series(&show, &episodes, Some(library_id))?;
        self.set_alternate_numbers(id, tmdb_id).await;
        let _ = self.fetch_details(id).await;
        self.title(id)
    }

    /// Fetch a series again and add episodes that are new. Returns how many were added.
    pub async fn refresh_series(&self, title_id: i64) -> CatalogResult<usize> {
        let title = self.title(title_id)?;
        // A series that AniDB alone knows is fetched again by the AniDB job, not from TMDB.
        if !title.external_ids.contains_key("tmdb_tv") && title.external_ids.contains_key("anidb") {
            self.mark_refreshed(title_id)?;
            return Ok(0);
        }
        let tmdb_id: i64 = title
            .external_ids
            .get("tmdb_tv")
            .and_then(|v| v.parse().ok())
            .ok_or(CatalogError::Invalid(format!("{} has no TMDB id.", title.name)))?;
        let before = title.items.len();
        let (show, episodes) = self.tmdb.show(tmdb_id).await?;
        self.upsert_series(&show, &episodes, None)?;
        self.set_alternate_numbers(title_id, tmdb_id).await;
        Ok(self.title(title_id)?.items.len().saturating_sub(before))
    }

    /// Note on each episode the season and number it has in the ordering releases often use,
    /// when TMDB knows one. A failure only means that such releases are not matched.
    async fn set_alternate_numbers(&self, title_id: i64, tmdb_id: i64) {
        let seasons: i64 = match self.db.read().and_then(|conn| {
            Ok(conn.query_row(
                "SELECT count(DISTINCT season_number) FROM item WHERE title_id = ?1 AND kind = 'episode' AND season_number > 0",
                [title_id],
                |r| r.get(0),
            )?)
        }) {
            Ok(seasons) => seasons,
            Err(_) => return,
        };
        let numbers = match self.tmdb.alternate_numbers(tmdb_id, seasons.max(0) as usize).await {
            Ok(numbers) => numbers,
            Err(error) => {
                tracing::debug!(title = title_id, %error, "no other episode ordering could be read");
                return;
            }
        };
        if numbers.is_empty() {
            return;
        }
        let mut conn = self.db.write();
        let Ok(tx) = conn.transaction() else { return };
        {
            let Ok(mut stmt) = tx.prepare(
                "UPDATE item SET alt_season = ?1, alt_episode = ?2
                  WHERE title_id = ?3 AND kind = 'episode' AND season_number = ?4 AND episode_number = ?5",
            ) else {
                return;
            };
            for ((season, episode), (alt_season, alt_episode)) in numbers {
                // Only where the two differ: the same numbers need no second look.
                let (alt_season, alt_episode) = if (season, episode) == (alt_season, alt_episode) {
                    (None, None)
                } else {
                    (Some(alt_season), Some(alt_episode))
                };
                let _ = stmt.execute(params![alt_season, alt_episode, title_id, season, episode]);
            }
        }
        let _ = tx.commit();
    }

    /// Titles whose details are due to be fetched again, the longest ago first. A running series
    /// is looked at once a day, a movie that is not out yet too, an artist once a
    /// week, an ended series every two weeks and a released movie once a month.
    pub fn titles_due_for_refresh(&self) -> CatalogResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id FROM title
              WHERE coalesce(refreshed_at, 0) < ?1 - 86400 * CASE
                      WHEN kind = 'series' AND coalesce(status, '') NOT IN ('Ended', 'Canceled') THEN 1
                      WHEN kind = 'series' THEN 14
                      WHEN kind = 'movie' AND coalesce(status, '') != 'Released' THEN 1
                      WHEN kind = 'movie' THEN 30
                      ELSE 7 END
              ORDER BY coalesce(refreshed_at, 0) LIMIT 50",
        )?;
        let ids = stmt.query_map([now()], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// Note that a title was looked at, so it is not due again at once.
    pub fn mark_refreshed(&self, title_id: i64) -> CatalogResult<()> {
        self.db.write().execute("UPDATE title SET refreshed_at = ?1 WHERE id = ?2", params![now(), title_id])?;
        Ok(())
    }

    /// Fetch a title's details again from where it came from. Returns how many new episodes or
    /// albums it brought.
    pub async fn refresh_title(&self, title_id: i64) -> CatalogResult<usize> {
        let title = self.title(title_id)?;
        let before = title.items.len();
        match title.kind.as_str() {
            "series" => return self.refresh_series(title_id).await,
            "artist" => {
                let (Some(mbid), Some(library_id)) = (title.external_ids.get("musicbrainz_artist"), title.library_id)
                else {
                    return Err(CatalogError::Invalid(format!("{} has no MusicBrainz id.", title.name)));
                };
                self.add_artist(mbid, library_id).await?;
            }
            _ => {
                let tmdb_id: i64 = title
                    .external_ids
                    .get("tmdb_movie")
                    .and_then(|v| v.parse().ok())
                    .ok_or(CatalogError::Invalid(format!("{} has no TMDB id.", title.name)))?;
                let movie = self.tmdb.movie(tmdb_id).await?;
                let conn = self.db.write();
                conn.execute(
                    "UPDATE title SET name = ?1, original_name = ?2, sort_name = ?3, year = ?4, overview = ?5, status = ?6,
                            runtime_minutes = ?7, release_date = ?8, poster_path = ?9, backdrop_path = ?10, refreshed_at = ?11
                      WHERE id = ?12",
                    params![
                        movie.title,
                        movie.original_title,
                        sort_name(&movie.title),
                        movie.year(),
                        movie.overview,
                        movie.status,
                        movie.runtime,
                        movie.release_date,
                        movie.poster_path,
                        movie.backdrop_path,
                        now(),
                        title_id
                    ],
                )?;
                conn.execute(
                    "UPDATE title SET original_language = coalesce(?1, original_language) WHERE id = ?2",
                    params![movie.original_language, title_id],
                )?;
                conn.execute(
                    "UPDATE item SET name = ?1, air_date = ?2 WHERE title_id = ?3 AND kind = 'movie'",
                    params![movie.title, movie.release_date, title_id],
                )?;
            }
        }
        Ok(self.title(title_id)?.items.len().saturating_sub(before))
    }

    /// Series that are still running and were not refreshed in the last `older_than_secs`.
    pub fn series_due_for_refresh(&self, older_than_secs: i64) -> CatalogResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id FROM title WHERE kind = 'series' AND coalesce(refreshed_at, 0) < ?1
               AND coalesce(status, '') NOT IN ('Ended', 'Canceled') ORDER BY refreshed_at LIMIT 50",
        )?;
        let ids = stmt.query_map([now() - older_than_secs], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// Insert the series or bring it up to date. Existing episodes keep their state.
    /// Series that AniDB alone knows and that are due to be looked at again, as (title, AniDB
    /// anime): one that runs every day, an ended one every month.
    pub fn anidb_series_due(&self) -> CatalogResult<Vec<(i64, i64)>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT t.id, a.value FROM title t JOIN external_id a ON a.title_id = t.id AND a.source = 'anidb'
              WHERE t.kind = 'series'
                AND NOT EXISTS (SELECT 1 FROM external_id e WHERE e.title_id = t.id AND e.source = 'tmdb_tv')
                AND coalesce(t.anidb_refreshed_at, 0) < ?1 - 86400 * CASE WHEN coalesce(t.status, '') = 'Ended' THEN 30 ELSE 1 END
              ORDER BY coalesce(t.anidb_refreshed_at, 0) LIMIT 3",
        )?;
        let rows = stmt
            .query_map([now()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter_map(|(id, aid)| Some((id, aid.parse().ok()?))).collect())
    }

    /// Put a series in the catalogue as AniDB has it, or bring one that is there up to date:
    /// one season, with the episodes numbered as AniDB numbers them. Returns the title and
    /// whether it is new.
    pub fn upsert_anidb_series(&self, series: &AnidbSeries, library_id: i64) -> CatalogResult<(i64, bool)> {
        let name = if series.english.trim().is_empty() { series.romaji.trim() } else { series.english.trim() };
        if name.is_empty() {
            return Err(CatalogError::Invalid(format!("AniDB gives no name for anime {}.", series.aid)));
        }
        let original = Some(series.romaji.trim()).filter(|romaji| !romaji.is_empty() && *romaji != name);
        let day = |seconds: i64| (seconds > 0).then(|| date_at(seconds));
        let status = if series.ended_at > 0 && series.ended_at <= now() { "Ended" } else { "Returning Series" };
        // The picture is named so that the image address can tell it is AniDB's.
        let poster = Some(series.picture.trim()).filter(|p| !p.is_empty()).map(|p| format!("/anidb-{p}"));
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        let t = now();
        let existing: Option<i64> = tx
            .query_row(
                "SELECT title_id FROM external_id WHERE source = 'anidb' AND value = ?1",
                [series.aid.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        let id = match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE title SET name = ?1, original_name = ?2, sort_name = ?3, status = ?4, poster_path = ?5,
                            refreshed_at = ?6, anidb_refreshed_at = ?6 WHERE id = ?7",
                    params![name, original, sort_name(name), status, poster, t, id],
                )?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO title (kind, library_id, name, original_name, sort_name, year, status, release_date,
                                        poster_path, added_at, refreshed_at, anidb_refreshed_at,
                                        original_language)
                     VALUES ('series', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?9, 'ja')",
                    params![
                        library_id,
                        name,
                        original,
                        sort_name(name),
                        series.year,
                        status,
                        day(series.aired_at),
                        poster,
                        t
                    ],
                )?;
                let id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO external_id (title_id, source, value) VALUES (?1, 'anidb', ?2)",
                    params![id, series.aid.to_string()],
                )?;
                id
            }
        };
        for episode in &series.episodes {
            tx.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, absolute_number, name, air_date,
                                   runtime_minutes, state, state_changed_at)
                 VALUES (?1, 'episode', 1, ?2, ?2, ?3, ?4, ?5, 'not_on_disk', ?6)
                 ON CONFLICT(title_id, season_number, episode_number) WHERE kind = 'episode'
                 DO UPDATE SET name = excluded.name, air_date = excluded.air_date, runtime_minutes = excluded.runtime_minutes",
                params![
                    id,
                    episode.number,
                    Some(episode.name.trim()).filter(|n| !n.is_empty()),
                    day(episode.aired_at),
                    (episode.minutes > 0).then_some(episode.minutes),
                    t
                ],
            )?;
        }
        for alias in &series.names {
            let alias = alias.trim();
            if !alias.is_empty() && alias != name {
                tx.execute("INSERT OR IGNORE INTO title_alias (title_id, name) VALUES (?1, ?2)", params![id, alias])?;
            }
        }
        tx.commit()?;
        Ok((id, existing.is_none()))
    }

    fn upsert_series(&self, show: &TmdbShow, episodes: &[TmdbEpisode], library_id: Option<i64>) -> CatalogResult<i64> {
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        let t = now();
        let existing: Option<i64> = tx
            .query_row(
                "SELECT title_id FROM external_id WHERE source = 'tmdb_tv' AND value = ?1",
                [show.id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        let runtime = show.episode_run_time.first().copied();
        let id = match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE title SET name = ?1, original_name = ?2, sort_name = ?3, overview = ?4, status = ?5,
                            poster_path = ?6, backdrop_path = ?7, refreshed_at = ?8 WHERE id = ?9",
                    params![
                        show.name,
                        show.original_name,
                        sort_name(&show.name),
                        show.overview,
                        show.status,
                        show.poster_path,
                        show.backdrop_path,
                        t,
                        id
                    ],
                )?;
                tx.execute(
                    "UPDATE title SET original_language = coalesce(?1, original_language) WHERE id = ?2",
                    params![show.original_language, id],
                )?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO title (kind, library_id, name, original_name, sort_name, year, overview, status,
                                        runtime_minutes, release_date, poster_path, backdrop_path, added_at, refreshed_at,
                                        original_language)
                     VALUES ('series', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13)",
                    params![
                        library_id,
                        show.name,
                        show.original_name,
                        sort_name(&show.name),
                        show.year(),
                        show.overview,
                        show.status,
                        runtime,
                        show.first_air_date,
                        show.poster_path,
                        show.backdrop_path,
                        t,
                        show.original_language
                    ],
                )?;
                let id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tmdb_tv', ?2)",
                    params![id, show.id.to_string()],
                )?;
                id
            }
        };
        if let Some(ids) = &show.external_ids {
            for (source, value) in [("imdb", ids.imdb_id.clone()), ("tvdb", ids.tvdb_id.map(|v| v.to_string()))] {
                if let Some(value) = value.filter(|v| !v.is_empty()) {
                    tx.execute(
                        "INSERT OR IGNORE INTO external_id (title_id, source, value) VALUES (?1, ?2, ?3)",
                        params![id, source, value],
                    )?;
                }
            }
        }
        for episode in episodes {
            tx.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, name, air_date, runtime_minutes,
                                   state, state_changed_at)
                 VALUES (?1, 'episode', ?2, ?3, ?4, ?5, ?6, 'not_on_disk', ?7)
                 ON CONFLICT(title_id, season_number, episode_number) WHERE kind = 'episode'
                 DO UPDATE SET name = excluded.name, air_date = excluded.air_date, runtime_minutes = excluded.runtime_minutes",
                params![
                    id,
                    episode.season_number,
                    episode.episode_number,
                    episode.name,
                    episode.air_date.as_deref().filter(|d| !d.is_empty()),
                    episode.runtime.or(runtime),
                    t
                ],
            )?;
        }
        // The other names of the show, as TMDB has them now. Names learned from AniDB stay.
        tx.execute("DELETE FROM title_alias WHERE title_id = ?1 AND source = 'tmdb'", [id])?;
        for alias in show.aliases() {
            tx.execute(
                "INSERT OR IGNORE INTO title_alias (title_id, name, source) VALUES (?1, ?2, 'tmdb')",
                params![id, alias],
            )?;
        }
        // The number of each episode counted from the first one of the series, specials left
        // out. Anime releases name episodes this way.
        tx.execute(
            "UPDATE item SET absolute_number = (
                 SELECT count(*) FROM item o
                  WHERE o.title_id = item.title_id AND o.kind = 'episode' AND o.season_number > 0
                    AND (o.season_number < item.season_number
                         OR (o.season_number = item.season_number AND o.episode_number <= item.episode_number)))
             WHERE title_id = ?1 AND kind = 'episode' AND season_number > 0",
            [id],
        )?;
        tx.commit()?;
        Ok(id)
    }
}

/// A folder name that is safe on every platform: letters, digits, spaces, dashes.
pub fn folder_name(name: &str) -> String {
    let cleaned: String =
        name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { ' ' }).collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The name used for sorting: lower case, without a leading article.
pub fn sort_name(name: &str) -> String {
    let trimmed = name.trim();
    let unquoted = trimmed
        .trim_start_matches(['\'', '"', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{00a1}', '\u{00bf}'])
        .trim_start();
    let base = if unquoted.chars().next().is_some_and(|c| c.is_alphanumeric()) { unquoted } else { trimmed };
    let lower = ar_parser::fold_accents(&base.to_lowercase());
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = lower.strip_prefix(article) {
            return rest.trim_start().to_string();
        }
    }
    lower
}

/// Names to sort by from before accents were left out. Looks at those alone that are not plain letters.
pub fn renew_sort_names(db: &Db) -> Result<usize, DbError> {
    let old: Vec<(i64, String, String)> = db
        .read()?
        .prepare("SELECT id, name, sort_name FROM title WHERE sort_name GLOB '*[^ -~]*'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut changed = 0;
    for (id, name, old) in old {
        let new = sort_name(&name);
        if new != old {
            changed += db.write().execute("UPDATE title SET sort_name = ?1 WHERE id = ?2", params![new, id])?;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn today_is_a_date() {
        let date = today();
        assert_eq!(date.len(), 10);
        assert!(date.as_str() > "2026-01-01" && date.as_str() < "2100-01-01", "{date}");
    }

    #[test]
    fn names() {
        assert_eq!(sort_name("The Matrix"), "matrix");
        assert_eq!(sort_name("A Quiet Place"), "quiet place");
        assert_eq!(sort_name("Them"), "them");
        assert_eq!(sort_name("L'Été à Łódź"), "l'ete a lodz");
        assert_eq!(folder_name("  Movies: 4K / HDR  "), "Movies 4K HDR");
        assert_eq!(folder_name("../../etc"), "etc");
    }
}
