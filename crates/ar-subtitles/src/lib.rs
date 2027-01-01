//! Finds subtitles for what is on disk and puts them beside the video.
//!
//! The source is OpenSubtitles.com, with the admin's own API key and account. For each item
//! AlphaReign asks for the languages that are wanted and that the video does not have yet, takes the
//! best match and writes it as `<video name>.<language>.srt`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ar_catalog::Catalog;
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, Settings};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

/// Job that looks for the subtitles of one item.
pub const JOB_SUBTITLES: &str = "subtitle_search";
/// Job that looks again for subtitles that were not found yet.
pub const JOB_SUBTITLE_RETRY: &str = "subtitle_retry";

#[derive(Debug, thiserror::Error)]
pub enum SubtitleError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Catalog(#[from] ar_catalog::CatalogError),
    #[error("OpenSubtitles could not be reached: {0}")]
    Unreachable(String),
    #[error("OpenSubtitles refused the request: {0}")]
    Refused(String),
    #[error("OpenSubtitles sent an answer AlphaReign cannot read: {0}")]
    BadAnswer(String),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
}

pub type SubtitleResult<T> = Result<T, SubtitleError>;

/// What a search for one item did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// Languages that were written now.
    pub written: Vec<String>,
    /// Languages that are wanted and that OpenSubtitles has nothing for yet.
    pub missing: Vec<String>,
}

#[derive(Clone)]
pub struct Subtitles {
    db: Db,
    settings: Settings,
    catalog: Catalog,
    base: String,
    http: reqwest::Client,
    /// The sign-in at OpenSubtitles, kept for as long as AlphaReign runs.
    token: Arc<Mutex<Option<String>>>,
    /// Pace requests to OpenSubtitles (~4 requests/sec max) during season-pack bursts.
    last_request: Arc<Mutex<Option<Instant>>>,
}

fn language_name_to_code(word: &str) -> Option<&'static str> {
    match word {
        "english" => Some("en"),
        "dutch" => Some("nl"),
        "german" => Some("de"),
        "french" => Some("fr"),
        "spanish" => Some("es"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        "japanese" => Some("ja"),
        "korean" => Some("ko"),
        "chinese" => Some("zh"),
        "russian" => Some("ru"),
        "polish" => Some("pl"),
        "swedish" => Some("sv"),
        "norwegian" => Some("no"),
        "danish" => Some("da"),
        "finnish" => Some("fi"),
        "turkish" => Some("tr"),
        "arabic" => Some("ar"),
        "hebrew" => Some("he"),
        "greek" => Some("el"),
        "czech" => Some("cs"),
        "hungarian" => Some("hu"),
        "romanian" => Some("ro"),
        "ukrainian" => Some("uk"),
        "vietnamese" => Some("vi"),
        "thai" => Some("th"),
        "indonesian" => Some("id"),
        "hindi" => Some("hi"),
        _ => None,
    }
}

/// True for a language code: two or three letters ("en"), or with a region ("pt-br", "zh-tw").
fn is_language(code: &str) -> bool {
    const SUB_EXTS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup"];
    if SUB_EXTS.contains(&code) {
        return false;
    }
    let letters = |part: &str| (2..=3).contains(&part.len()) && part.chars().all(|c| c.is_ascii_lowercase());
    match code.split_once('-') {
        Some((language, region)) => {
            letters(language) && (2..=4).contains(&region.len()) && region.chars().all(|c| c.is_ascii_alphanumeric())
        }
        None => letters(code),
    }
}

/// The languages in a setting such as "en, nl, pt-br": lower case, no doubles.
pub fn languages(setting: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    setting
        .split([',', ' ', ';'])
        .map(|part| {
            let clean = part.trim().to_lowercase().replace('_', "-");
            language_name_to_code(&clean).map_or(clean, str::to_string)
        })
        .filter(|part| is_language(part))
        .filter(|part| seen.insert(part.clone()))
        .collect()
}

/// The three-letter codes video files use for a two-letter language.
const THREE_LETTER: &[(&str, &[&str])] = &[
    ("en", &["eng"]),
    ("nl", &["nld", "dut"]),
    ("de", &["deu", "ger"]),
    ("fr", &["fra", "fre"]),
    ("es", &["spa"]),
    ("it", &["ita"]),
    ("pt", &["por"]),
    ("ja", &["jpn"]),
    ("ko", &["kor"]),
    ("zh", &["zho", "chi"]),
    ("ru", &["rus"]),
    ("pl", &["pol"]),
    ("sv", &["swe"]),
    ("no", &["nor", "nob"]),
    ("da", &["dan"]),
    ("fi", &["fin"]),
    ("tr", &["tur"]),
    ("ar", &["ara"]),
    ("he", &["heb"]),
    ("el", &["ell", "gre"]),
    ("cs", &["ces", "cze"]),
    ("hu", &["hun"]),
    ("ro", &["ron", "rum"]),
    ("uk", &["ukr"]),
    ("vi", &["vie"]),
    ("th", &["tha"]),
    ("id", &["ind"]),
    ("hi", &["hin"]),
    ("bg", &["bul"]),
    ("hr", &["hrv"]),
    ("sr", &["srp"]),
    ("sk", &["slk", "slo"]),
    ("sl", &["slv"]),
    ("et", &["est"]),
    ("lv", &["lav"]),
    ("lt", &["lit"]),
    ("fa", &["fas", "per"]),
    ("ms", &["msa", "may"]),
    ("ca", &["cat"]),
    ("is", &["isl", "ice"]),
];

/// True when a track or file marked `have` ("eng", "en", "pt-BR") gives the wanted language ("en", "pt-br").
/// A region is not told apart: a Portuguese track counts for "pt-br".
pub fn same_language(wanted: &str, have: &str) -> bool {
    let base = |code: &str| {
        let code = code.to_lowercase();
        let code = code.split(['-', '_']).next().unwrap_or_default().to_string();
        if let Some(two) = language_name_to_code(&code) {
            return two.to_string();
        }
        THREE_LETTER.iter().find(|(_, three)| three.contains(&code.as_str())).map_or(code, |(two, _)| two.to_string())
    };
    !have.is_empty() && base(wanted) == base(have)
}

/// The hash OpenSubtitles knows a video file by: its size, plus the sum of the 64-bit numbers
/// in its first and its last 64 KB. `None` for a file too small to have one.
pub fn movie_hash(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const CHUNK: u64 = 65_536;
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size < CHUNK * 2 {
        return None;
    }
    let mut hash = size;
    let mut buffer = vec![0u8; CHUNK as usize];
    for start in [0, size - CHUNK] {
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut buffer).ok()?;
        for word in buffer.as_chunks::<8>().0 {
            hash = hash.wrapping_add(u64::from_le_bytes(*word));
        }
    }
    Some(format!("{hash:016x}"))
}

/// The languages a video already has subtitle files for: `Heat.en.srt` and `Heat.en.forced.srt` give "en".
pub fn languages_on_disk(video: &Path) -> BTreeSet<String> {
    let stem = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    ar_catalog::subtitle_siblings(video)
        .iter()
        .filter_map(|path| {
            // Strip the subtitle extension (`.srt`, `.ass`, ...) first so `Movie.srt` never yields `"srt"`.
            let sub_stem = path.file_stem()?.to_string_lossy().into_owned();
            let rest = sub_stem.strip_prefix(&stem)?.strip_prefix('.')?;
            let raw = rest.split('.').next()?.to_lowercase().replace('_', "-");
            Some(language_name_to_code(&raw).map_or(raw, str::to_string))
        })
        .filter(|tag| is_language(tag))
        .collect()
}

impl Subtitles {
    pub fn new(db: Db, settings: Settings, catalog: Catalog) -> Self {
        let base =
            std::env::var("AR_OPENSUBTITLES_BASE").unwrap_or_else(|_| "https://api.opensubtitles.com/api/v1".into());
        Self::with_base(db, settings, catalog, &base)
    }

    pub fn with_base(db: Db, settings: Settings, catalog: Catalog, base: &str) -> Self {
        let http = reqwest::Client::builder()
            // OpenSubtitles asks every app to name itself in this form.
            .user_agent(concat!("AlphaReign v", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();
        Self {
            db,
            settings,
            catalog,
            base: base.trim_end_matches('/').to_string(),
            http,
            token: Arc::default(),
            last_request: Arc::default(),
        }
    }

    /// True when subtitles are switched on and the API key and languages are set.
    pub fn is_configured(&self) -> bool {
        self.settings.get_bool("subtitles.enabled")
            && !self.settings.get_text("subtitles.opensubtitles_api_key").is_empty()
            && !languages(&self.settings.get_text("subtitles.languages")).is_empty()
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header("api-key", self.settings.get_text("subtitles.opensubtitles_api_key"))
            .header("accept", "application/json")
    }

    async fn json(&self, request: reqwest::RequestBuilder) -> SubtitleResult<Value> {
        {
            const PACE: Duration = Duration::from_millis(250);
            let mut last = self.last_request.lock().await;
            if let Some(prev) = *last
                && prev.elapsed() < PACE
            {
                tokio::time::sleep(PACE - prev.elapsed()).await;
            }
            *last = Some(Instant::now());
        }
        let response = request.send().await.map_err(|e| SubtitleError::Unreachable(e.without_url().to_string()))?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(body);
        }
        let said = body["message"].as_str().or_else(|| body["errors"][0].as_str()).unwrap_or("no reason given");
        Err(match status.as_u16() {
            401 | 403 => SubtitleError::Refused(format!("the API key or the sign-in is wrong ({said})")),
            406 | 429 => SubtitleError::Refused(format!("the limit of the account is reached ({said})")),
            _ => SubtitleError::Unreachable(format!("it answered {status} ({said})")),
        })
    }

    /// Check the API key and, when given, the user name and password.
    pub async fn test(&self) -> SubtitleResult<String> {
        *self.token.lock().await = None;
        match self.sign_in().await? {
            Some(_) => Ok("The key and the sign-in work.".into()),
            None => {
                self.json(self.request(reqwest::Method::GET, "/infos/formats")).await?;
                Ok("The key works. Without a user name and password only a few downloads a day are allowed.".into())
            }
        }
    }

    /// The token of the account, signing in when there is none yet. `None` when no account is set.
    async fn sign_in(&self) -> SubtitleResult<Option<String>> {
        let (username, password) = (
            self.settings.get_text("subtitles.opensubtitles_username"),
            self.settings.get_text("subtitles.opensubtitles_password"),
        );
        if username.is_empty() || password.is_empty() {
            return Ok(None);
        }
        let mut token = self.token.lock().await;
        if let Some(token) = token.as_ref() {
            return Ok(Some(token.clone()));
        }
        let answer = self
            .json(
                self.request(reqwest::Method::POST, "/login")
                    .json(&json!({"username": username, "password": password})),
            )
            .await?;
        let fresh =
            answer["token"].as_str().ok_or_else(|| SubtitleError::BadAnswer("no token after the sign-in".into()))?;
        *token = Some(fresh.to_string());
        Ok(Some(fresh.to_string()))
    }

    /// Look for the wanted subtitles of one item and write what is found beside its video.
    pub async fn find_for_item(&self, item_id: i64) -> SubtitleResult<Found> {
        let all = self.settings.get_text("subtitles.languages");
        // (title id, kind, season, episode, library id, path, release name)
        type Row = (i64, String, Option<i64>, Option<i64>, i64, String, Option<String>, Option<String>);
        let row: Option<Row> = self
            .db
            .read()?
            .query_row(
                "SELECT i.title_id, i.kind, i.season_number, i.episode_number, f.library_id, f.path, f.release_name, f.media_info
                 FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
                 WHERE i.id = ?1 AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
                 ORDER BY f.id DESC LIMIT 1",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .optional()?;
        let Some((title_id, kind, season, episode, library_id, path, release, media_info)) = row else {
            // The file is gone again; there is nothing to find subtitles for.
            return Ok(Found::default());
        };
        // A library can have languages of its own.
        let own: Option<String> = self
            .db
            .read()?
            .query_row("SELECT subtitle_languages FROM library WHERE id = ?1", [library_id], |r| r.get(0))
            .optional()?
            .flatten();
        let wanted = languages(own.as_deref().unwrap_or(&all));
        let video = self.catalog.library_path(&self.catalog.library(library_id)?).join(&path);
        // A subtitle track inside the video counts the same as a file beside it.
        let mut have: Vec<String> = languages_on_disk(&video).into_iter().collect();
        if self.settings.get_bool("subtitles.count_embedded")
            && let Some(info) =
                media_info.as_deref().and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        {
            have.extend(
                info["subtitleLanguages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l.as_str())
                    .map(str::to_string),
            );
        }
        // With the setting on, a language the sound is in needs no subtitle.
        let info = media_info.as_deref().and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
        let spoken: Vec<String> = match (&info, self.settings.get_bool("subtitles.skip_spoken")) {
            (Some(info), true) => info["audioLanguages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l.as_str())
                .map(str::to_string)
                .collect(),
            _ => vec![],
        };
        let needed: Vec<String> = wanted
            .into_iter()
            .filter(|language| !have.iter().chain(&spoken).any(|h| same_language(language, h)))
            .collect();
        if needed.is_empty() || !video.is_file() {
            return Ok(Found::default());
        }
        let title = self.catalog.title(title_id)?;
        let mut query: Vec<(&str, String)> = vec![("languages", needed.join(","))];
        match (kind.as_str(), season, episode) {
            ("episode", Some(season), Some(episode)) => {
                let Some(tmdb) = title.external_ids.get("tmdb_tv") else {
                    return Ok(Found { missing: needed, ..Default::default() });
                };
                query.push(("parent_tmdb_id", tmdb.clone()));
                query.push(("season_number", season.to_string()));
                query.push(("episode_number", episode.to_string()));
            }
            _ => {
                let Some(tmdb) = title.external_ids.get("tmdb_movie") else {
                    return Ok(Found { missing: needed, ..Default::default() });
                };
                query.push(("tmdb_id", tmdb.clone()));
            }
        }
        // The hash of the file finds the subtitles that were made for this very file.
        if let Some(hash) = movie_hash(&video) {
            query.push(("moviehash", hash));
        }
        // OpenSubtitles wants the parameters in the order of the alphabet.
        query.sort();
        let answer = self.json(self.request(reqwest::Method::GET, "/subtitles").query(&query)).await?;
        let results = answer["data"].as_array().cloned().unwrap_or_default();
        let group = release
            .as_deref()
            .and_then(|r| {
                ar_parser::parse_episode(r)
                    .and_then(|e| e.release.release_group)
                    .or_else(|| ar_parser::parse_movie(r).and_then(|m| m.release_group))
                    .or_else(|| ar_parser::parse_anime_posted(r).and_then(|a| a.group))
            })
            .map(|g| g.to_lowercase())
            .filter(|g| g.len() >= 2);

        // Subtitles somebody said are wrong for this video are not taken again.
        let blocked: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT file_id FROM subtitle_block WHERE item_id = ?1")?;
            stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        // Subtitles for people who hear badly also describe the sounds: `avoid` them when
        // there is another, `prefer` them, or take `only` them.
        let hearing = self.settings.get_text("subtitles.hearing_impaired");
        let exact_only = self.settings.get_bool("subtitles.exact_only");
        let mut found = Found::default();
        for language in needed {
            let same_release = |a: &serde_json::Value| {
                group.as_deref().is_some_and(|g| a["release"].as_str().is_some_and(|r| r.to_lowercase().contains(g)))
            };
            let same_file = |a: &serde_json::Value| a["moviehash_match"].as_bool().unwrap_or(false);
            // The best match: one made for this very file, then for the same release, then the
            // one most people took.
            let best = results
                .iter()
                .filter(|s| s["attributes"]["language"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(&language)))
                .filter(|s| {
                    s["attributes"]["files"][0]["file_id"].as_i64().is_some_and(|file| !blocked.contains(&file))
                })
                .filter(|s| !exact_only || same_file(&s["attributes"]) || same_release(&s["attributes"]))
                .filter(|s| hearing != "only" || s["attributes"]["hearing_impaired"].as_bool().unwrap_or(false))
                .max_by_key(|s| {
                    let a = &s["attributes"];
                    let for_hearing = a["hearing_impaired"].as_bool().unwrap_or(false);
                    let fits = if hearing == "prefer" { for_hearing } else { !for_hearing };
                    (same_file(a), same_release(a), fits, a["download_count"].as_i64().unwrap_or(0))
                });
            let Some(best) = best else {
                found.missing.push(language);
                continue;
            };
            let file_id = best["attributes"]["files"][0]["file_id"].as_i64().unwrap_or_default();
            let text = self.download(file_id).await?;
            let target = subtitle_path(&video, &language);
            std::fs::write(&target, to_utf8(text))?;
            self.db.write().execute(
                "INSERT INTO subtitle_taken (item_id, language, file_id, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(item_id, language) DO UPDATE SET file_id = excluded.file_id, at = excluded.at",
                params![item_id, language, file_id, ar_db::now()],
            )?;
            tracing::info!(item = item_id, %language, file = %target.display(), "subtitle written");
            found.written.push(language);
        }
        Ok(found)
    }

    /// The subtitles of an item are wrong: delete the files AlphaReign fetched for it, remember which
    /// they were so that they are not taken again, and say how many went.
    pub fn block_subtitles(&self, item_id: i64) -> SubtitleResult<usize> {
        if ar_db::hands_off::item(&self.db, item_id)? {
            return Ok(0);
        }
        let taken: Vec<(String, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT language, file_id FROM subtitle_taken WHERE item_id = ?1")?;
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let video: Option<(i64, String)> = self
            .db
            .read()?
            .query_row(
                "SELECT library_id, path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL ORDER BY id DESC LIMIT 1",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let mut removed = 0;
        for (language, file_id) in &taken {
            self.db.write().execute(
                "INSERT OR IGNORE INTO subtitle_block (item_id, file_id, language, at) VALUES (?1, ?2, ?3, ?4)",
                params![item_id, file_id, language, ar_db::now()],
            )?;
            if let Some((library_id, path)) = &video {
                let video = self.catalog.library_path(&self.catalog.library(*library_id)?).join(path);
                if std::fs::remove_file(subtitle_path(&video, language)).is_ok() {
                    removed += 1;
                }
            }
        }
        self.db.write().execute("DELETE FROM subtitle_taken WHERE item_id = ?1", [item_id])?;
        Ok(removed)
    }

    async fn download(&self, file_id: i64) -> SubtitleResult<Vec<u8>> {
        let mut answer = None;
        for attempt in 0..2 {
            let mut request = self.request(reqwest::Method::POST, "/download").json(&json!({"file_id": file_id}));
            let used_token = self.sign_in().await?;
            if let Some(token) = &used_token {
                request = request.bearer_auth(token);
            }
            match self.json(request).await {
                Ok(ok) => {
                    answer = Some(ok);
                    break;
                }
                Err(SubtitleError::Refused(msg))
                    if attempt == 0 && used_token.is_some() && msg.starts_with("the API key or the sign-in") =>
                {
                    *self.token.lock().await = None;
                }
                Err(err) => return Err(err),
            }
        }
        let answer = answer.ok_or_else(|| SubtitleError::Refused("the sign-in expired".into()))?;
        let link =
            answer["link"].as_str().ok_or_else(|| SubtitleError::BadAnswer("no link to the subtitle file".into()))?;
        let response =
            self.http.get(link).send().await.map_err(|e| SubtitleError::Unreachable(e.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(SubtitleError::Unreachable(format!("the subtitle file answered {}", response.status())));
        }
        let bytes = response.bytes().await.map_err(|e| SubtitleError::Unreachable(e.without_url().to_string()))?;
        // A subtitle file is small text; anything huge is not one.
        if bytes.is_empty() || bytes.len() > 5 * 1024 * 1024 {
            return Err(SubtitleError::BadAnswer("the subtitle file has an impossible size".into()));
        }
        Ok(bytes.to_vec())
    }

    /// Items that came on disk in the last `days` days. The retry job looks at each again;
    /// one that has every wanted language costs no request.
    pub fn recent_items(&self, days: i64) -> SubtitleResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT f.item_id FROM media_file f JOIN item i ON i.id = f.item_id
             WHERE f.deleted_at IS NULL AND f.added_at > ?1 AND i.state IN ('on_disk', 'watched') ORDER BY f.added_at DESC",
        )?;
        Ok(stmt.query_map([ar_db::now() - days * 86_400], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }
}

/// `Heat (1995).mkv` and `en` give `Heat (1995).en.srt`.
/// Subtitle text as UTF-8. Files in an old Western encoding are common; every player reads UTF-8.
fn to_utf8(bytes: Vec<u8>) -> Vec<u8> {
    // A byte order mark says what it is; valid UTF-8 is kept as it is.
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return rest.to_vec();
    }
    if std::str::from_utf8(&bytes).is_ok() {
        return bytes;
    }
    // Anything else is read as Windows-1252, the usual one for Western subtitles. It is Latin-1
    // with quotation marks, dashes and the like in the 32 places Latin-1 leaves empty.
    const UPPER: [char; 32] = [
        '€', ' ', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', ' ', 'Ž', ' ', ' ', '‘', '’', '“', '”', '•',
        '–', '—', '˜', '™', 'š', '›', 'œ', ' ', 'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|byte| match byte {
            0x80..=0x9F => UPPER[(*byte - 0x80) as usize],
            other => *other as char,
        })
        .collect::<String>()
        .into_bytes()
}

pub fn subtitle_path(video: &Path, language: &str) -> PathBuf {
    PathBuf::from(format!("{}.{language}.srt", video.with_extension("").display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_setting_is_read_loosely() {
        assert_eq!(languages("en, NL;de  en xx1 toolong"), ["en", "nl", "de"]);
        assert_eq!(languages("English, Spanish"), ["en", "es"]);
        assert!(languages("").is_empty());
        assert_eq!(languages("pt-BR, zh_tw, en-toolong1"), ["pt-br", "zh-tw"]);
        assert!(!is_language("srt"));
    }

    #[test]
    fn a_track_inside_the_video_gives_its_language() {
        assert!(same_language("en", "eng"));
        assert!(same_language("nl", "dut"));
        assert!(same_language("pt-br", "por"));
        assert!(same_language("pt-br", "pt-BR"));
        assert!(!same_language("en", "jpn"));
        assert!(!same_language("en", ""));
    }

    #[test]
    fn old_encodings_become_utf8_and_utf8_stays() {
        assert_eq!(to_utf8("café".as_bytes().to_vec()), "café".as_bytes());
        assert_eq!(to_utf8(vec![0xEF, 0xBB, 0xBF, b'a']), b"a");
        // "It’s café" in Windows-1252.
        assert_eq!(
            String::from_utf8(to_utf8(vec![b'I', b't', 0x92, b's', b' ', b'c', b'a', b'f', 0xE9])).unwrap(),
            "It’s café"
        );
    }

    #[test]
    fn the_hash_of_a_video_is_its_size_plus_its_two_ends() {
        let path = std::env::temp_dir().join(format!("alphareign-moviehash-{}", std::process::id()));
        // 131 072 zero bytes: every word is 0, so the hash is the size.
        std::fs::write(&path, vec![0u8; 131_072]).unwrap();
        assert_eq!(movie_hash(&path).as_deref(), Some("0000000000020000"));
        std::fs::write(&path, vec![0u8; 100]).unwrap();
        assert_eq!(movie_hash(&path), None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_subtitle_is_named_after_its_video() {
        assert_eq!(
            subtitle_path(Path::new("/m/Heat (1995) Bluray-1080p.mkv"), "en"),
            Path::new("/m/Heat (1995) Bluray-1080p.en.srt")
        );
    }
}
