//! Runs an indexer definition: makes the search request the definition describes, reads the
//! rows of the answer, and gives each row as a release.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use scraper::Html;
use serde_yaml::Value as Yaml;

use crate::filters;
use crate::select::{select_all, text_without};
use crate::template::{Variables, render};

#[derive(Debug, thiserror::Error)]
pub enum CardigannError {
    #[error("the definition cannot be read: {0}")]
    BadDefinition(String),
    #[error("AlphaReign cannot use this indexer yet: {0}")]
    Unsupported(String),
    #[error("the site could not be reached: {0}")]
    Unreachable(String),
    #[error("the site refused the request: {0}")]
    Refused(String),
    /// It was asked too often.
    #[error("the site refused the request: {0}")]
    LimitReached(String),
}

/// One thing the admin fills in for an indexer: a user name, a cookie, a choice.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub name: String,
    /// `text`, `password`, `checkbox`, `select` or `info`.
    pub kind: String,
    pub label: String,
    pub default: String,
    /// For a `select`: value and what to show.
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct Definition {
    raw: Yaml,
    pub id: String,
    pub name: String,
    pub description: String,
    /// `public`, `semi-private` or `private`.
    pub access: String,
    pub language: String,
    pub links: Vec<String>,
    pub settings: Vec<Setting>,
    /// `none`, `cookie`, `get`, `form` or `post`.
    pub login: String,
    /// Seconds to wait between two requests to the site.
    pub request_delay: f64,
}

fn text(value: Option<&Yaml>) -> String {
    match value {
        Some(Yaml::String(s)) => s.clone(),
        Some(Yaml::Number(n)) => n.to_string(),
        Some(Yaml::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

impl Definition {
    pub fn parse(yaml: &str) -> Result<Self, CardigannError> {
        let raw: Yaml = serde_yaml::from_str(yaml).map_err(|e| CardigannError::BadDefinition(e.to_string()))?;
        let id = text(raw.get("id"));
        if id.is_empty() || raw.get("search").is_none() {
            return Err(CardigannError::BadDefinition("it has no id or no search part".into()));
        }
        let links: Vec<String> = match raw.get("links") {
            Some(Yaml::Sequence(list)) => {
                list.iter().map(|l| text(Some(l))).filter(|l| l.starts_with("http")).collect()
            }
            _ => vec![],
        };
        let mut settings: Vec<Setting> = match raw.get("settings") {
            Some(Yaml::Sequence(list)) => list
                .iter()
                .map(|s| Setting {
                    name: text(s.get("name")),
                    kind: text(s.get("type")),
                    label: text(s.get("label")),
                    default: text(s.get("default")),
                    options: match s.get("options") {
                        Some(Yaml::Mapping(map)) => map.iter().map(|(k, v)| (text(Some(k)), text(Some(v)))).collect(),
                        _ => vec![],
                    },
                })
                .filter(|s| !s.name.is_empty())
                .collect(),
            _ => vec![],
        };
        let login = match raw.get("login") {
            None | Some(Yaml::Null) => "none".to_string(),
            Some(login) => match text(login.get("method")).as_str() {
                "" => "form".to_string(),
                method => method.to_string(),
            },
        };
        // A definition with a sign-in and no settings of its own asks for a user name and a password.
        if settings.is_empty() && matches!(login.as_str(), "form" | "post") {
            for (name, kind, label) in [("username", "text", "Username"), ("password", "password", "Password")] {
                settings.push(Setting {
                    name: name.into(),
                    kind: kind.into(),
                    label: label.into(),
                    default: String::new(),
                    options: vec![],
                });
            }
        }
        Ok(Self {
            name: text(raw.get("name")),
            description: text(raw.get("description")),
            access: text(raw.get("type")),
            language: text(raw.get("language")),
            request_delay: raw.get("requestDelay").and_then(Yaml::as_f64).unwrap_or(0.0),
            id,
            links,
            settings,
            login,
            raw,
        })
    }

    /// Why AlphaReign cannot search this site yet, or `None` when it can.
    pub fn unsupported(&self) -> Option<String> {
        let search = &self.raw["search"];
        let paths = search.get("paths").and_then(Yaml::as_sequence).cloned().unwrap_or_default();
        if paths.is_empty() && search.get("path").is_none() {
            return Some("it has no search address".into());
        }
        let login = &self.raw["login"];
        if matches!(self.login.as_str(), "form" | "post") && login.get("captcha").is_some() {
            return Some("its sign-in asks for a captcha".into());
        }
        if !matches!(self.login.as_str(), "none" | "cookie" | "get" | "form" | "post" | "oneurl") {
            return Some(format!("its way of signing in ({}) is not known to AlphaReign", self.login));
        }
        None
    }

    /// A word of warning for the admin, when the site is known to be hard for programs.
    pub fn warning(&self) -> Option<String> {
        self.settings.iter().any(|s| s.kind == "info_flaresolverr").then(|| {
            "This site often sits behind a browser check. To pass it, run FlareSolverr and give its address under Torrent sites in Settings."
                .to_string()
        })
    }
}

/// What to look for.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// The words: a title, or a title with what else tells the release apart.
    pub keywords: String,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub year: Option<i64>,
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<String>,
    pub tvdb_id: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// `movie`, `tv`, `music` or `search`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    /// A magnet link, or the address of a .torrent file.
    pub download: String,
    /// What names the release at the site: the address of its page.
    pub guid: String,
    pub size_bytes: i64,
    pub seeders: Option<i64>,
    pub published_at: Option<i64>,
    /// The site does not count this download against the ratio.
    pub freeleech: bool,
}

/// "1.4 GB", "700 MiB", "123456" to bytes.
pub fn parse_size(text: &str) -> i64 {
    static SIZE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)([\d.,]+)\s*([kmgtp]?)(i?b)?(?:ytes?)?").expect("pattern is valid")
    });
    let cleaned = text.trim().replace('\u{a0}', " ");
    let Some(found) = SIZE.captures(&cleaned) else { return 0 };
    let digits = &found[1];
    // "1,4" is a decimal comma; "1,234,567" has thousands.
    let number: f64 = if digits.matches(',').count() == 1
        && !digits.contains('.')
        && digits.rsplit(',').next().is_some_and(|d| d.len() != 3)
    {
        digits.replace(',', ".").parse().unwrap_or(0.0)
    } else {
        digits.replace(',', "").parse().unwrap_or(0.0)
    };
    let scale = match found.get(2).map(|m| m.as_str().to_lowercase()).as_deref() {
        Some("k") => 1024f64,
        Some("m") => 1024f64.powi(2),
        Some("g") => 1024f64.powi(3),
        Some("t") => 1024f64.powi(4),
        Some("p") => 1024f64.powi(5),
        _ => 1.0,
    };
    (number * scale) as i64
}

fn absolute(base: &str, address: &str) -> String {
    let address = address.trim();
    if address.is_empty()
        || address.starts_with("http://")
        || address.starts_with("https://")
        || address.starts_with("magnet:")
    {
        return address.to_string();
    }
    let base = base.trim_end_matches('/');
    if let Some(rest) = address.strip_prefix("//") {
        return format!("https://{rest}");
    }
    if address.starts_with('/') {
        // The site's root: scheme and host of the base.
        let root = base
            .find("://")
            .and_then(|at| base[at + 3..].find('/').map(|slash| &base[..at + 3 + slash]))
            .unwrap_or(base);
        return format!("{root}{address}");
    }
    format!("{base}/{address}")
}

/// The categories of the site that hold what the query is for.
fn site_categories(definition: &Definition, kind: &str) -> Vec<String> {
    let wanted: &[&str] = match kind {
        "movie" => &["Movies"],
        "tv" => &["TV"],
        "music" => &["Audio"],
        _ => &[],
    };
    let mut ids: Vec<String> = Vec::new();
    if let Some(Yaml::Sequence(list)) = definition.raw["caps"].get("categorymappings") {
        for entry in list {
            let cat = text(entry.get("cat"));
            let id = text(entry.get("id"));
            if !id.is_empty() && wanted.iter().any(|w| cat.starts_with(w)) && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

fn variables(definition: &Definition, config: &BTreeMap<String, String>, base: &str, query: &Query) -> Variables {
    let mut v = Variables::default();
    v.set(".True", "True");
    v.set(".False", "");
    v.set(".Config.sitelink", format!("{}/", base.trim_end_matches('/')));
    v.set(".Today.Year", chrono::Utc::now().format("%Y").to_string());
    for setting in &definition.settings {
        let value = config.get(&setting.name).cloned().unwrap_or_else(|| setting.default.clone());
        let value = match setting.kind.as_str() {
            "checkbox" => {
                if value == "true" || value == "True" || value == "1" {
                    "True".to_string()
                } else {
                    String::new()
                }
            }
            _ => value,
        };
        v.set(&format!(".Config.{}", setting.name), value);
    }
    let opt = |value: &Option<String>| value.clone().unwrap_or_default();
    let number = |value: Option<i64>| value.map(|n| n.to_string()).unwrap_or_default();
    v.set(".Query.Type", query.kind.clone());
    v.set(".Query.Q", query.keywords.clone());
    v.set(".Query.Season", number(query.season));
    v.set(".Query.Ep", number(query.episode));
    v.set(".Query.Year", number(query.year));
    v.set(".Query.IMDBID", opt(&query.imdb_id));
    v.set(".Query.IMDBIDShort", opt(&query.imdb_id).trim_start_matches("tt").to_string());
    v.set(".Query.TMDBID", opt(&query.tmdb_id));
    v.set(".Query.TVDBID", opt(&query.tvdb_id));
    v.set(".Query.Artist", opt(&query.artist));
    v.set(".Query.Album", opt(&query.album));
    v.set(".Query.Limit", "100");
    v.set(".Query.Offset", "0");
    let episode = match (query.season, query.episode) {
        (Some(season), Some(episode)) => format!("S{season:02}E{episode:02}"),
        (Some(season), None) => format!("S{season:02}"),
        _ => String::new(),
    };
    v.set(".Query.Episode", episode.clone());
    for (name, kind) in
        [("IsMovieSearch", "movie"), ("IsTVSearch", "tv"), ("IsMusicSearch", "music"), ("IsSearch", "search")]
    {
        v.set(&format!(".Query.{name}"), if query.kind == kind { "True" } else { "" });
    }
    v.set(".Query.IsImdbQuery", if query.imdb_id.is_some() { "True" } else { "" });
    let keywords =
        [query.keywords.clone(), episode].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    v.set(".Query.Keywords", keywords.clone());
    let filtered = filters::apply(keywords, definition.raw["search"].get("keywordsfilters"), &v);
    v.set(".Keywords", filtered);
    v.set_list(".Categories", site_categories(definition, &query.kind));
    v
}

fn inputs(map: Option<&Yaml>, variables: &Variables, into: &mut Vec<(String, String)>, raw: &mut Vec<String>) {
    if let Some(Yaml::Mapping(map)) = map {
        for (key, value) in map {
            let key = text(Some(key));
            let value = render(&text(Some(value)), variables);
            if key == "$raw" {
                raw.push(value);
            } else {
                into.retain(|(known, _)| *known != key);
                into.push((key, value));
            }
        }
    }
}

#[derive(Clone)]
struct Clearance {
    cookies: String,
    user_agent: Option<String>,
    at: Instant,
}

const SESSION_TTL: Duration = Duration::from_secs(20 * 60);
const CLEARANCE_TTL: Duration = Duration::from_secs(25 * 60);

/// Cached signed-in clients per `(definition.id, base, config)` so multi-query episode searches do
/// not hit private trackers with repeated login POSTs.
static SESSIONS: LazyLock<Mutex<HashMap<u64, (Instant, reqwest::Client)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Cached FlareSolverr cookies and User-Agent per host so subsequent GETs/POSTs/downloads carry clearance.
static CLEARANCES: LazyLock<Mutex<HashMap<String, Clearance>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn host_key(address: &str) -> String {
    reqwest::Url::parse(address).ok().and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase())).unwrap_or_default()
}

fn session_key(definition: &Definition, base: &str, config: &BTreeMap<String, String>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    definition.id.hash(&mut hasher);
    definition.login.hash(&mut hasher);
    base.hash(&mut hasher);
    config.hash(&mut hasher);
    host_clearance(base).map(|c| c.cookies).hash(&mut hasher);
    hasher.finish()
}

fn host_clearance(address: &str) -> Option<Clearance> {
    let host = host_key(address);
    if host.is_empty() {
        return None;
    }
    let mut map = CLEARANCES.lock().unwrap_or_else(|p| p.into_inner());
    map.retain(|_, c| c.at.elapsed() < CLEARANCE_TTL);
    map.get(&host).cloned()
}

fn invalidate_session(key: u64) {
    SESSIONS.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
}

fn http(
    definition: &Definition,
    config: &BTreeMap<String, String>,
    base: &str,
) -> Result<reqwest::Client, CardigannError> {
    let clearance = host_clearance(base);
    let mut cookie_parts: Vec<String> = Vec::new();
    if definition.login == "cookie"
        && let Some(cookie) = config.get("cookie").filter(|c| !c.trim().is_empty())
    {
        cookie_parts.push(cookie.trim().to_string());
    }
    if let Some(c) = &clearance
        && !c.cookies.is_empty()
    {
        cookie_parts.push(c.cookies.clone());
    }
    // In the store that also takes the cookies of the sign-in. Given as a header they would keep
    // the store's own from being sent, and would go to every other server too.
    let jar = reqwest::cookie::Jar::default();
    if let Ok(site) = reqwest::Url::parse(base) {
        let domain = match site.domain() {
            Some(domain) if domain.contains('.') => format!("; Domain={domain}"),
            _ => String::new(),
        };
        for cookie in cookie_parts.iter().flat_map(|part| part.split(';')).map(str::trim).filter(|c| c.contains('=')) {
            jar.add_cookie_str(&format!("{cookie}; Path=/{domain}"), &site);
        }
    }
    let agent = config
        .get("useragent")
        .filter(|a| !a.trim().is_empty())
        .cloned()
        .or_else(|| clearance.and_then(|c| c.user_agent))
        .unwrap_or_else(|| "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0".to_string());
    reqwest::Client::builder()
        .user_agent(agent)
        .cookie_provider(std::sync::Arc::new(jar))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| CardigannError::Unreachable(e.to_string()))
}

async fn signed_in_client(
    definition: &Definition,
    config: &BTreeMap<String, String>,
    base: &str,
    variables: &Variables,
) -> Result<(u64, reqwest::Client, bool), CardigannError> {
    let key = session_key(definition, base, config);
    if matches!(definition.login.as_str(), "form" | "post") {
        let cached = {
            let mut map = SESSIONS.lock().unwrap_or_else(|p| p.into_inner());
            map.retain(|_, (at, _)| at.elapsed() < SESSION_TTL);
            map.get(&key).map(|(_, client)| client.clone())
        };
        if let Some(client) = cached {
            return Ok((key, client, true));
        }
    }
    let client = http(definition, config, base)?;
    sign_in(definition, &client, base, variables).await?;
    if matches!(definition.login.as_str(), "form" | "post") {
        let mut map = SESSIONS.lock().unwrap_or_else(|p| p.into_inner());
        if map.len() >= 128 {
            map.retain(|_, (at, _)| at.elapsed() < SESSION_TTL);
        }
        map.insert(key, (Instant::now(), client.clone()));
    }
    Ok((key, client, false))
}

/// The address of a FlareSolverr, a program that passes the browser check some sites put in
/// front of their pages. Empty means there is none.
static SOLVER: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// Tell the engine where a FlareSolverr runs, or that there is none (an empty address).
pub fn set_flaresolverr(address: &str) {
    let address = address.trim().trim_end_matches('/').to_string();
    if let Ok(mut solver) = SOLVER.write() {
        *solver = address;
    }
}

/// True when an answer is the browser check of a protection service and not the site's page.
fn is_browser_check(status: reqwest::StatusCode, body: &str) -> bool {
    (status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::SERVICE_UNAVAILABLE)
        && ["Just a moment", "cf-chl", "challenge-platform", "DDoS-Guard", "Checking your browser"]
            .iter()
            .any(|mark| body.contains(mark))
}

/// Fetch a page through FlareSolverr, cache its clearance cookies/User-Agent for the host, and give the page's text.
async fn solve(solver: &str, address: &str) -> Result<String, CardigannError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| CardigannError::Unreachable(e.to_string()))?;
    let answer: serde_json::Value = client
        .post(format!("{solver}/v1"))
        .json(&serde_json::json!({"cmd": "request.get", "url": address, "maxTimeout": 60_000}))
        .send()
        .await
        .map_err(|e| CardigannError::Unreachable(format!("FlareSolverr did not answer ({})", e.without_url())))?
        .json()
        .await
        .map_err(|e| {
            CardigannError::Unreachable(format!(
                "FlareSolverr sent an answer AlphaReign cannot read ({})",
                e.without_url()
            ))
        })?;
    if answer["status"].as_str() != Some("ok") {
        return Err(CardigannError::Refused(format!(
            "FlareSolverr could not pass the browser check: {}",
            answer["message"].as_str().unwrap_or("no reason given")
        )));
    }
    let host = host_key(address);
    if !host.is_empty() {
        let cookies = answer["solution"]["cookies"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|c| Some(format!("{}={}", c["name"].as_str()?, c["value"].as_str()?)))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        let user_agent = answer["solution"]["userAgent"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string);
        if !cookies.is_empty() || user_agent.is_some() {
            CLEARANCES
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(host, Clearance { cookies, user_agent, at: Instant::now() });
        }
    }
    let body = answer["solution"]["response"].as_str().unwrap_or_default();
    // A browser shows JSON and plain text inside a <pre>; the site's own text is what is wanted.
    if let Some(start) = body.find("<pre")
        && let Some(open) = body[start..].find('>')
        && let Some(end) = body.rfind("</pre>")
        && start + open < end
        && !body.contains("<table")
    {
        let inner = &body[start + open + 1..end];
        return Ok(inner.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&"));
    }
    Ok(body.to_string())
}

async fn send(request: reqwest::RequestBuilder) -> Result<String, CardigannError> {
    // Kept for the case that the site answers with a browser check: only a plain GET can be asked again.
    let again = request.try_clone().and_then(|r| r.build().ok()).filter(|r| r.method() == reqwest::Method::GET);
    let response = request.send().await.map_err(|e| CardigannError::Unreachable(e.without_url().to_string()))?;
    let status = response.status();
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::SERVICE_UNAVAILABLE {
        let body = response.text().await.unwrap_or_default();
        if is_browser_check(status, &body) {
            let solver = SOLVER.read().map(|s| s.clone()).unwrap_or_default();
            return match (solver.is_empty(), again) {
                (false, Some(request)) => solve(&solver, request.url().as_str()).await,
                (true, _) => Err(CardigannError::Refused(
                    "it shows a browser check. Run FlareSolverr and give its address in Settings to pass it".into(),
                )),
                (false, None) => Err(CardigannError::Refused(
                    "it shows a browser check on a request FlareSolverr cannot make for AlphaReign".into(),
                )),
            };
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            return Err(CardigannError::Refused(format!(
                "it answered {status}; the sign-in may be wrong, or the site blocks programs"
            )));
        }
        return Err(CardigannError::Unreachable(format!("it answered {status}")));
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(CardigannError::Refused(format!(
            "it answered {status}; the sign-in may be wrong, or the site blocks programs"
        )));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(CardigannError::LimitReached("it says AlphaReign asks too often".into()));
    }
    if !status.is_success() {
        return Err(CardigannError::Unreachable(format!("it answered {status}")));
    }
    response.text().await.map_err(|e| CardigannError::Unreachable(e.without_url().to_string()))
}

/// Sign in with the form or post the definition describes. The session stays in the client's cookies.
async fn sign_in(
    definition: &Definition,
    client: &reqwest::Client,
    base: &str,
    variables: &Variables,
) -> Result<(), CardigannError> {
    let login = &definition.raw["login"];
    if !matches!(definition.login.as_str(), "form" | "post") {
        return Ok(());
    }
    let page_address = absolute(base, &render(&text(login.get("path")), variables));
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut target = page_address.clone();
    if definition.login == "form" {
        // The form on the page gives the hidden fields a sign-in needs and where to send it.
        let page = send(client.get(&page_address)).await?;
        let document = Html::parse_document(&page);
        let form_selector = match text(login.get("form")) {
            s if s.is_empty() => "form".to_string(),
            s => s,
        };
        if let Some(form) = select_all(document.root_element(), &form_selector).into_iter().next() {
            for input in select_all(form, "input") {
                if let Some(name) = input.value().attr("name") {
                    fields.push((name.to_string(), input.value().attr("value").unwrap_or_default().to_string()));
                }
            }
            if let Some(action) = form.value().attr("action").filter(|a| !a.is_empty()) {
                target = absolute(&page_address, action);
            }
        }
    }
    let mut raw = Vec::new();
    inputs(login.get("inputs"), variables, &mut fields, &mut raw);
    let answer = send(client.post(&target).form(&fields)).await?;
    // The definition names what a failed sign-in shows.
    if let Some(Yaml::Sequence(errors)) = login.get("error") {
        let document = Html::parse_document(&answer);
        for error in errors {
            let selector = text(error.get("selector"));
            if selector.is_empty() {
                continue;
            }
            if let Some(element) = select_all(document.root_element(), &selector).into_iter().next() {
                let message = element.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
                return Err(CardigannError::Refused(format!(
                    "the sign-in failed: {}",
                    message.chars().take(200).collect::<String>()
                )));
            }
        }
    }
    Ok(())
}

/// Read one value out of a JSON row: `name`, `a.b`, or `..name` for the row's parent.
fn json_path<'a>(
    row: &'a serde_json::Value,
    parent: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    let (mut current, path) = match path.strip_prefix("..") {
        Some(rest) => (parent, rest),
        None => (row, path),
    };
    for part in path.split('.').filter(|p| !p.is_empty() && *p != "$") {
        // "items[0]" and "items:first" mean the first of a list.
        let (name, first) = match part.split_once(['[', ':']) {
            Some((name, _)) => (name, true),
            None => (part, false),
        };
        if !name.is_empty() {
            current = current.get(name)?;
        }
        if first {
            current = current.get(0)?;
        }
    }
    Some(current)
}

fn json_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The fields of one row, in the order the definition gives them. `read` gets a field's
/// value from the row; `None` means the row does not have it.
fn fields_of_row(
    definition: &Definition,
    variables: &Variables,
    read: &dyn Fn(&Yaml, &Variables) -> Option<String>,
) -> Option<BTreeMap<String, String>> {
    let Yaml::Mapping(fields) = &definition.raw["search"]["fields"] else { return None };
    let mut variables = variables.clone();
    let mut row: BTreeMap<String, String> = BTreeMap::new();
    for (key, field) in fields {
        // "title|optional" and the like: the part after the bar is an old way to mark the field.
        let full = text(Some(key));
        let name = full.split('|').next().unwrap_or(&full).to_string();
        // A field can be only a selector: `title: td.name`.
        let field = match field {
            Yaml::String(selector) => {
                let mut map = serde_yaml::Mapping::new();
                map.insert(Yaml::String("selector".into()), Yaml::String(selector.clone()));
                Yaml::Mapping(map)
            }
            other => other.clone(),
        };
        let optional = field.get("optional").and_then(Yaml::as_bool).unwrap_or(false) || full.contains("|optional");
        let value = match field.get("text") {
            Some(template) => Some(render(&text(Some(template)), &variables)),
            None => read(&field, &variables),
        };
        let value = match value {
            Some(value) => filters::apply(value, field.get("filters"), &variables),
            None => String::new(),
        };
        let value = value.trim().to_string();
        let value = if value.is_empty() { render(&text(field.get("default")), &variables) } else { value };
        if value.is_empty() && !optional && matches!(name.as_str(), "title") {
            return None;
        }
        variables.set(&format!(".Result.{name}"), value.clone());
        row.insert(name, value);
    }
    Some(row)
}

fn to_found(row: &BTreeMap<String, String>, base: &str) -> Option<Found> {
    let get = |name: &str| row.get(name).map(|v| v.trim()).filter(|v| !v.is_empty());
    let title = get("title")?.to_string();
    let download = if let Some(magnet) = get("magnet").filter(|m| m.starts_with("magnet:")) {
        magnet.to_string()
    } else if let Some(hash) = get("infohash").filter(|h| h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit())) {
        format!("magnet:?xt=urn:btih:{}&dn={}", hash.to_lowercase(), filters::url_encode(&title))
    } else {
        absolute(base, get("download")?)
    };
    let details = get("details").map(|d| absolute(base, d));
    Some(Found {
        guid: details.unwrap_or_else(|| download.clone()),
        size_bytes: get("size").map(parse_size).unwrap_or(0),
        seeders: get("seeders").and_then(|s| s.replace(',', "").parse().ok()),
        freeleech: get("downloadvolumefactor").and_then(|f| f.trim().parse::<f64>().ok()).is_some_and(|f| f == 0.0),
        published_at: get("date").and_then(filters::fuzzy_time),
        title,
        download,
    })
}

/// Make an XML answer readable by the HTML reader, which is the one the selectors work on.
///
/// HTML knows no self-closing tags for names of its own choosing, drops CDATA sections, and
/// reads `<link>` as a tag with no content. So `<a/>` becomes `<a></a>`, a CDATA section
/// becomes plain escaped text, and `link` becomes `xlink`.
fn xml_as_html(body: &str) -> String {
    use std::sync::LazyLock;
    static CDATA: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?s)<!\[CDATA\[(.*?)\]\]>").expect("pattern is valid"));
    static SELF_CLOSING: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"<([A-Za-z][\w:.-]*)((?:\s[^<>]*?)?)/>").expect("pattern is valid"));
    static LINK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"<(/?)link(\s|>)").expect("pattern is valid"));
    static PROLOG: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?s)^\s*<\?xml.*?\?>").expect("pattern is valid"));
    let body = PROLOG.replace(body, "");
    let body = CDATA.replace_all(&body, |found: &regex::Captures| {
        found[1].replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    });
    let body = SELF_CLOSING.replace_all(&body, "<$1$2></$1>");
    LINK.replace_all(&body, "<${1}xlink$2").into_owned()
}

/// A selector written for XML, as the HTML reader needs it: tag names in small letters, and
/// `link` as `xlink`. What is in brackets and quotes is left as it is.
fn xml_selector(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len() + 4);
    let mut word = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            let lower = word.to_lowercase();
            out.push_str(if lower == "link" { "xlink" } else { &lower });
            word.clear();
        }
    };
    let mut previous = ' ';
    for c in selector.chars() {
        if let Some(open) = quote {
            out.push(c);
            if c == open {
                quote = None;
            }
        } else if depth > 0 {
            out.push(c);
            match c {
                '[' | '(' => depth += 1,
                ']' | ')' => depth -= 1,
                '"' | '\'' => quote = Some(c),
                _ => {}
            }
        } else if c.is_alphanumeric() || c == '_' || c == '-' {
            // A class, an id or a pseudo-class keeps its letters.
            if word.is_empty() && matches!(previous, '.' | '#' | ':') {
                out.push(c);
                previous = if c.is_alphanumeric() { previous } else { c };
                continue;
            }
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
            match c {
                '[' | '(' => depth += 1,
                '"' | '\'' => quote = Some(c),
                _ => {}
            }
            previous = c;
            continue;
        }
        if !(c.is_alphanumeric() || c == '_' || c == '-') {
            previous = c;
        }
    }
    flush(&mut word, &mut out);
    out
}

fn html_rows(definition: &Definition, variables: &Variables, body: &str, base: &str, xml: bool) -> Vec<Found> {
    let converted;
    let body = if xml {
        converted = xml_as_html(body);
        converted.as_str()
    } else {
        body
    };
    let fit = |selector: String| if xml { xml_selector(&selector) } else { selector };
    let rows = &definition.raw["search"]["rows"];
    let selector = fit(render(&text(rows.get("selector")), variables));
    let document = Html::parse_document(body);
    let skip = rows.get("after").and_then(Yaml::as_u64).unwrap_or(0) as usize;
    let mut found = Vec::new();
    for row in select_all(document.root_element(), &selector).into_iter().skip(skip) {
        let read = |field: &Yaml, variables: &Variables| -> Option<String> {
            let selector = fit(render(&text(field.get("selector")), variables));
            let element = if selector.is_empty() { Some(row) } else { select_all(row, &selector).into_iter().next() };
            // `case` gives a fixed value for the first of its selectors that the row matches.
            if let Some(Yaml::Mapping(cases)) = field.get("case") {
                let within = element.unwrap_or(row);
                for (case, value) in cases {
                    let case = fit(text(Some(case)));
                    if case == "*"
                        || !select_all(within, &case).is_empty()
                        || scraper::Selector::parse(&case).is_ok_and(|s| s.matches(&within))
                    {
                        return Some(render(&text(Some(value)), variables));
                    }
                }
                return None;
            }
            let element = element?;
            match field.get("attribute").map(|a| text(Some(a))) {
                Some(attribute) => element.value().attr(&attribute).map(str::to_string),
                None => Some(text_without(element, field.get("remove").and_then(Yaml::as_str))),
            }
        };
        if let Some(fields) = fields_of_row(definition, variables, &read)
            && let Some(release) = to_found(&fields, base)
        {
            found.push(release);
        }
    }
    found
}

fn json_rows(definition: &Definition, variables: &Variables, body: &str, base: &str) -> Vec<Found> {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(body) else { return Vec::new() };
    let rows = &definition.raw["search"]["rows"];
    let selector = render(&text(rows.get("selector")), variables);
    let holder =
        json_path(&answer, &answer, selector.trim_start_matches('$').trim_start_matches('.')).unwrap_or(&answer);
    let parents: Vec<&serde_json::Value> = match holder {
        serde_json::Value::Array(list) => list.iter().collect(),
        serde_json::Value::Object(_) => vec![holder],
        _ => vec![],
    };
    // With `attribute` each row holds a list of its own, and every entry of it is a release.
    let attribute = text(rows.get("attribute"));
    let mut found = Vec::new();
    for parent in parents {
        let entries: Vec<&serde_json::Value> = if attribute.is_empty() {
            vec![parent]
        } else {
            match json_path(parent, parent, &attribute) {
                Some(serde_json::Value::Array(list)) => list.iter().collect(),
                Some(other) => vec![other],
                None => vec![],
            }
        };
        for entry in entries {
            let read = |field: &Yaml, variables: &Variables| -> Option<String> {
                let selector = render(&text(field.get("selector")), variables);
                json_path(entry, parent, &selector).map(json_text)
            };
            if let Some(fields) = fields_of_row(definition, variables, &read)
                && let Some(release) = to_found(&fields, base)
            {
                found.push(release);
            }
        }
    }
    found
}

/// The link to hand to the torrent downloader for a release. Many sites give only the
/// address of the release's page in the search; the definition then says where on that page
/// the magnet link or the .torrent file is.
pub async fn resolve_download(
    definition: &Definition,
    config: &BTreeMap<String, String>,
    base: Option<&str>,
    address: &str,
) -> Result<String, CardigannError> {
    let download = &definition.raw["download"];
    let has_steps = download.get("selectors").is_some() || download.get("infohash").is_some();
    if address.starts_with("magnet:") || !has_steps {
        return Ok(address.to_string());
    }
    let base = base
        .filter(|b| !b.trim().is_empty())
        .map(str::to_string)
        .or_else(|| definition.links.first().cloned())
        .unwrap_or_default();
    let base = base.trim_end_matches('/').to_string();
    let variables = variables(definition, config, &base, &Query::default());
    let (sess_key, client, was_cached) = signed_in_client(definition, config, &base, &variables).await?;
    let page = match send(client.get(address)).await {
        Ok(page) => page,
        Err(CardigannError::Refused(_)) if was_cached => {
            invalidate_session(sess_key);
            let (_, fresh, _) = signed_in_client(definition, config, &base, &variables).await?;
            send(fresh.get(address)).await?
        }
        Err(err) => return Err(err),
    };
    let document = Html::parse_document(&page);
    let root = document.root_element();
    let read = |step: &Yaml, default_attribute: Option<&str>| -> Option<String> {
        let selector = render(&text(step.get("selector")), &variables);
        let element = select_all(root, &selector).into_iter().next()?;
        let attribute = step.get("attribute").map(|a| text(Some(a))).or(default_attribute.map(str::to_string));
        let value = match attribute {
            Some(attribute) => element.value().attr(&attribute)?.to_string(),
            None => element.text().collect::<String>(),
        };
        let value = filters::apply(value, step.get("filters"), &variables).trim().to_string();
        (!value.is_empty()).then_some(value)
    };
    if let Some(infohash) = download.get("infohash")
        && let Some(hash) = infohash.get("hash").and_then(|step| read(step, None))
        && hash.len() == 40
    {
        let title = infohash.get("title").and_then(|step| read(step, None)).unwrap_or_default();
        return Ok(format!("magnet:?xt=urn:btih:{}&dn={}", hash.to_lowercase(), filters::url_encode(&title)));
    }
    if let Some(Yaml::Sequence(steps)) = download.get("selectors") {
        for step in steps {
            if let Some(link) = read(step, Some("href")) {
                return Ok(absolute(address, &link));
            }
        }
        return Err(CardigannError::Refused(
            "the release's page has no download link where the definition expects it".into(),
        ));
    }
    Ok(address.to_string())
}

/// Fetch the .torrent file of a release with the site's sign-in. A private site gives the file
/// only to a signed-in session, so the torrent downloader cannot fetch it by itself.
pub async fn fetch_torrent(
    definition: &Definition,
    config: &BTreeMap<String, String>,
    base: Option<&str>,
    address: &str,
) -> Result<Vec<u8>, CardigannError> {
    let base = base
        .filter(|b| !b.trim().is_empty())
        .map(str::to_string)
        .or_else(|| definition.links.first().cloned())
        .unwrap_or_default();
    let base = base.trim_end_matches('/').to_string();
    let variables = variables(definition, config, &base, &Query::default());
    for attempt in 0..2 {
        let (sess_key, client, was_cached) = signed_in_client(definition, config, &base, &variables).await?;
        let response =
            client.get(address).send().await.map_err(|e| CardigannError::Unreachable(e.without_url().to_string()))?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(|e| CardigannError::Unreachable(e.without_url().to_string()))?;
        if (status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::SERVICE_UNAVAILABLE)
            && is_browser_check(status, &String::from_utf8_lossy(&bytes))
        {
            let solver = SOLVER.read().map(|s| s.clone()).unwrap_or_default();
            if !solver.is_empty() && attempt == 0 {
                invalidate_session(sess_key);
                let _ = solve(&solver, if base.is_empty() { address } else { &base }).await?;
                continue;
            }
        }
        if !status.is_success() {
            if was_cached && attempt == 0 {
                invalidate_session(sess_key);
                continue;
            }
            return Err(CardigannError::Refused(format!("it answered {status} for the torrent file")));
        }
        // A torrent file is a bencoded dictionary. Anything else is a sign-in page or an error page.
        if bytes.first() != Some(&b'd') || bytes.len() > 20 * 1024 * 1024 {
            if was_cached && attempt == 0 {
                invalidate_session(sess_key);
                continue;
            }
            return Err(CardigannError::Refused(
                "it gave a page and not a torrent file; the sign-in may have run out".into(),
            ));
        }
        return Ok(bytes.to_vec());
    }
    Err(CardigannError::Refused("it gave a page and not a torrent file; the sign-in may have run out".into()))
}

/// Search a site as its definition describes. `config` holds what the admin filled in.
pub async fn search(
    definition: &Definition,
    config: &BTreeMap<String, String>,
    base: Option<&str>,
    query: &Query,
) -> Result<Vec<Found>, CardigannError> {
    if let Some(reason) = definition.unsupported() {
        return Err(CardigannError::Unsupported(reason));
    }
    let base = base
        .filter(|b| !b.trim().is_empty())
        .map(str::to_string)
        .or_else(|| definition.links.first().cloned())
        .ok_or_else(|| CardigannError::BadDefinition("it names no address of the site".into()))?;
    let base = base.trim_end_matches('/').to_string();
    let variables = variables(definition, config, &base, query);
    let (mut sess_key, mut client, mut was_cached) = signed_in_client(definition, config, &base, &variables).await?;

    let search = &definition.raw["search"];
    let paths: Vec<Yaml> = match search.get("paths") {
        Some(Yaml::Sequence(list)) => list.clone(),
        // The old form: one `path` beside the inputs.
        _ => vec![search.clone()],
    };
    let mut found: Vec<Found> = Vec::new();
    let mut last_error = None;
    for (index, path) in paths.iter().enumerate() {
        if index > 0 && definition.request_delay > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(definition.request_delay.min(10.0))).await;
        }
        let address = absolute(&base, &render(&text(path.get("path")), &variables));
        let (mut fields, mut raw) = (Vec::new(), Vec::new());
        inputs(search.get("inputs"), &variables, &mut fields, &mut raw);
        inputs(path.get("inputs"), &variables, &mut fields, &mut raw);
        let post = text(path.get("method")).eq_ignore_ascii_case("post");
        let build_request = |client: &reqwest::Client| {
            let mut request = if post {
                client.post(&address).form(&fields)
            } else {
                let mut full = address.clone();
                let mut parts: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{}={}", filters::url_encode(k), filters::url_encode(v)))
                    .collect();
                parts.extend(raw.iter().cloned());
                if !parts.is_empty() {
                    full.push(if full.contains('?') { '&' } else { '?' });
                    full.push_str(&parts.join("&"));
                }
                client.get(full)
            };
            if let Some(Yaml::Mapping(headers)) = search.get("headers") {
                for (name, value) in headers {
                    let value = match value {
                        Yaml::Sequence(list) => list.first().map(|v| text(Some(v))).unwrap_or_default(),
                        other => text(Some(other)),
                    };
                    request = request.header(text(Some(name)), render(&value, &variables));
                }
            }
            request
        };
        let mut body = match send(build_request(&client)).await {
            Ok(body) => body,
            Err(CardigannError::Refused(_)) if was_cached => {
                invalidate_session(sess_key);
                (sess_key, client, was_cached) = signed_in_client(definition, config, &base, &variables).await?;
                match send(build_request(&client)).await {
                    Ok(body) => body,
                    Err(error) => {
                        last_error = Some(error);
                        continue;
                    }
                }
            }
            Err(error) => {
                last_error = Some(error);
                continue;
            }
        };
        let kind = text(path.get("response").and_then(|r| r.get("type")));
        let mut rows = if kind == "json" {
            json_rows(definition, &variables, &body, &base)
        } else {
            html_rows(definition, &variables, &body, &base, kind == "xml")
        };
        if rows.is_empty() && was_cached && body.to_ascii_lowercase().contains("type=\"password\"") {
            invalidate_session(sess_key);
            if let Ok((fresh_key, fresh_client, _)) = signed_in_client(definition, config, &base, &variables).await {
                sess_key = fresh_key;
                client = fresh_client;
                was_cached = false;
                if let Ok(retried) = send(build_request(&client)).await {
                    body = retried;
                    rows = if kind == "json" {
                        json_rows(definition, &variables, &body, &base)
                    } else {
                        html_rows(definition, &variables, &body, &base, kind == "xml")
                    };
                }
            }
        }
        for release in rows {
            if !found.iter().any(|known| known.guid == release.guid) {
                found.push(release);
            }
        }
    }
    match (found.is_empty(), last_error) {
        (true, Some(error)) => Err(error),
        _ => Ok(found),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML_DEFINITION: &str = r#"
id: example
name: Example
type: public
links: ["https://example.test/"]
settings:
  - {name: sort, type: select, default: seeders, options: {seeders: Seeders, date: Date}}
search:
  paths:
    - path: /search
  inputs:
    q: "{{ .Keywords }}"
    s: "{{ .Config.sort }}"
  rows:
    selector: table.results tr:has(a.name)
  fields:
    category:
      selector: td:nth-child(1)
    title:
      selector: a.name
      remove: span
    details:
      selector: a.name
      attribute: href
    magnet:
      selector: a[href^="magnet:"]
      attribute: href
    size:
      selector: td.size
    seeders:
      selector: td.seeds
    date:
      selector: td.date
      filters:
        - {name: dateparse, args: "yyyy-MM-dd HH:mm"}
"#;

    #[test]
    fn a_page_of_rows_becomes_releases() {
        let definition = Definition::parse(HTML_DEFINITION).unwrap();
        assert_eq!(
            (definition.id.as_str(), definition.login.as_str(), definition.unsupported()),
            ("example", "none", None)
        );
        let page = r#"<table class="results">
          <tr><th>Cat</th><th>Name</th></tr>
          <tr><td>TV</td><td><a class="name" href="/t/1">Show.S01E02.1080p <span>NEW</span></a>
              <a href="magnet:?xt=urn:btih:abc">m</a></td><td class="size">1.4 GB</td><td class="seeds">1,234</td><td class="date">2024-01-24 09:39</td></tr>
          <tr><td>TV</td><td><a class="name" href="/t/2">No magnet here</a></td><td class="size">1 MB</td></tr>
        </table>"#;
        let variables = variables(&definition, &BTreeMap::new(), "https://example.test", &Query::default());
        let found = html_rows(&definition, &variables, page, "https://example.test", false);
        assert_eq!(found.len(), 1);
        let release = &found[0];
        assert_eq!(release.title, "Show.S01E02.1080p");
        assert_eq!(release.download, "magnet:?xt=urn:btih:abc");
        assert_eq!(release.guid, "https://example.test/t/1");
        assert_eq!((release.seeders, release.published_at), (Some(1234), Some(1706089140)));
        assert_eq!(release.size_bytes, (1.4 * 1024.0 * 1024.0 * 1024.0) as i64);
    }

    #[test]
    fn a_json_answer_becomes_releases() {
        let definition = Definition::parse(
            r#"
id: jsonsite
name: Json site
type: public
links: ["https://api.example.test/"]
search:
  paths:
    - path: /api
      response: {type: json}
  rows:
    selector: data.movies
    attribute: torrents
  fields:
    title_part:
      selector: ..title
    quality:
      selector: quality
    title:
      text: "{{ .Result.title_part }} {{ .Result.quality }}"
    infohash:
      selector: hash
    size:
      selector: size_bytes
    seeders:
      selector: seeds
"#,
        )
        .unwrap();
        let body = r#"{"data":{"movies":[{"title":"Sintel","torrents":[
            {"quality":"1080p","hash":"08ADA5A7A6183AAE1E09D831DF6748D566095A10","size_bytes":129302391,"seeds":9},
            {"quality":"720p","hash":"short","size_bytes":1,"seeds":1}]}]}}"#;
        let variables = variables(&definition, &BTreeMap::new(), "https://api.example.test", &Query::default());
        let found = json_rows(&definition, &variables, body, "https://api.example.test");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Sintel 1080p");
        assert!(
            found[0].download.starts_with("magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel")
        );
        assert_eq!((found[0].size_bytes, found[0].seeders), (129302391, Some(9)));
    }

    #[test]
    fn sizes_and_addresses() {
        assert_eq!(parse_size("700 MiB"), 700 * 1024 * 1024);
        assert_eq!(parse_size("1,4 GB"), (1.4 * 1024.0 * 1024.0 * 1024.0) as i64);
        assert_eq!(parse_size("1,234,567"), 1234567);
        assert_eq!(absolute("https://a.test/x", "/t/1"), "https://a.test/t/1");
        assert_eq!(absolute("https://a.test", "t/1"), "https://a.test/t/1");
        assert_eq!(absolute("https://a.test", "magnet:?x"), "magnet:?x");
    }

    #[test]
    fn an_xml_answer_becomes_releases() {
        let definition = Definition::parse(
            r#"
id: xmlsite
name: Xml site
type: public
links: ["https://xml.example.test/"]
search:
  paths:
    - path: /rss
      response: {type: xml}
  rows:
    selector: rss > channel > item
  fields:
    title: {selector: title}
    details: {selector: link}
    download: {selector: enclosure, attribute: url}
    size: {selector: "[name=size]", attribute: value}
    seeders: {selector: "[name=seeders]", attribute: value}
    date: {selector: pubDate}
"#,
        )
        .unwrap();
        assert_eq!(definition.unsupported(), None);
        let body = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed" xmlns:atom="http://www.w3.org/2005/Atom">
  <channel>
    <atom:link href="https://xml.example.test/rss" rel="self" />
    <title>The site</title>
    <item>
      <title><![CDATA[Show.S01E02.1080p <WEB> & more]]></title>
      <link>https://xml.example.test/t/1</link>
      <pubDate>Wed, 21 Jan 2026 10:00:00 +0000</pubDate>
      <enclosure url="https://xml.example.test/dl/1.torrent" length="1000" type="application/x-bittorrent" />
      <torznab:attr name="size" value="1073741824" />
      <torznab:attr name="seeders" value="12" />
    </item>
    <item>
      <title>Second</title>
      <link>https://xml.example.test/t/2</link>
      <enclosure url="/dl/2.torrent" length="5" type="application/x-bittorrent"/>
      <torznab:attr name="seeders" value="3"/>
    </item>
  </channel>
</rss>"#;
        let variables = Variables::default();
        let found = html_rows(&definition, &variables, body, "https://xml.example.test/", true);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].title, "Show.S01E02.1080p <WEB> & more");
        assert_eq!(found[0].guid, "https://xml.example.test/t/1");
        assert_eq!(found[0].download, "https://xml.example.test/dl/1.torrent");
        assert_eq!((found[0].size_bytes, found[0].seeders), (1_073_741_824, Some(12)));
        assert!(found[0].published_at.is_some());
        assert_eq!(found[1].download, "https://xml.example.test/dl/2.torrent");
    }

    #[test]
    fn xml_selectors_are_fitted_to_the_html_reader() {
        assert_eq!(xml_selector("rss > channel > item"), "rss > channel > item");
        assert_eq!(xml_selector("pubDate"), "pubdate");
        assert_eq!(xml_selector("link"), "xlink");
        assert_eq!(xml_selector("[name=tvdbId]"), "[name=tvdbId]");
        assert_eq!(xml_selector("free_button:contains(Only Upload)"), "free_button:contains(Only Upload)");
        assert_eq!(xml_selector("fileSize, size"), "filesize, size");
    }
}
