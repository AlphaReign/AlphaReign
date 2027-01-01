//! The rules of a Sonarr or Radarr, as it keeps them: quality profiles, custom formats, sizes, names and folders
//! (docs/takeover.md, part 2). They are only read. What they mean in AlphaReign ar-takeover says.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::apps::{AppClient, AppKind, list_of, text};
use crate::{AppTitle, SourceError};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppRules {
    pub profiles: Vec<AppProfile>,
    pub formats: Vec<AppFormat>,
    /// Qualities with a smallest or largest size, in MB for a minute of running time.
    pub sizes: Vec<AppSize>,
    pub names: AppNames,
    pub root_folders: Vec<String>,
    pub tags: BTreeMap<i64, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppProfile {
    pub id: i64,
    pub name: String,
    pub upgrades: bool,
    /// The place in `qualities` at which a file is good enough. None when the app names one that is not allowed.
    pub cutoff: Option<usize>,
    /// What is allowed, best first. Names that stand together are equally good there.
    pub qualities: Vec<Vec<String>>,
    pub min_score: i64,
    /// A file is good enough at this score. 0 is the same as not set.
    pub cutoff_score: i64,
    /// Custom format to its score, without those that count nothing.
    pub scores: BTreeMap<i64, i64>,
    /// Radarr: the language a release must have, unless it is any.
    pub language: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppFormat {
    pub id: i64,
    pub name: String,
    pub conditions: Vec<AppCondition>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppCondition {
    /// Such as `ReleaseTitleSpecification`.
    pub kind: String,
    pub negate: bool,
    pub required: bool,
    pub fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppSize {
    pub quality: String,
    pub min: f64,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppNames {
    /// The app gives files its own names.
    pub renames: bool,
    pub folder: String,
    pub file: String,
}

impl AppClient {
    /// The rules of Sonarr or Radarr, and every title it keeps.
    pub async fn rules(&self) -> Result<(AppRules, Vec<AppTitle>), SourceError> {
        if self.kind() == AppKind::Shoko {
            return Err(SourceError::Invalid("Shoko has no rules about files.".into()));
        }
        let profiles = self.get("/api/v3/qualityprofile", &[]).await?;
        let formats = self.get("/api/v3/customformat", &[]).await?;
        let sizes = self.get("/api/v3/qualitydefinition", &[]).await?;
        let names = self.get("/api/v3/config/naming", &[]).await?;
        let roots = self.get("/api/v3/rootfolder", &[]).await?;
        let tags = self.get("/api/v3/tag", &[]).await?;
        let rules = AppRules {
            profiles: list_of(&profiles)?.iter().filter_map(profile).collect(),
            formats: list_of(&formats)?.iter().filter_map(format).collect(),
            sizes: list_of(&sizes)?.iter().filter_map(size).collect(),
            names: names_of(self.kind(), &names),
            root_folders: list_of(&roots)?.iter().filter_map(|r| r["path"].as_str().map(str::to_string)).collect(),
            tags: list_of(&tags)?.iter().filter_map(|t| Some((t["id"].as_i64()?, text(&t["label"])))).collect(),
        };
        Ok((rules, self.titles().await?))
    }
}

fn profile(p: &Value) -> Option<AppProfile> {
    // The app lists the worst first. A group has its qualities in `items`, a single one has it in `quality`.
    let allowed: Vec<&Value> =
        p["items"].as_array()?.iter().rev().filter(|item| item["allowed"].as_bool().unwrap_or(false)).collect();
    let id_of = |item: &Value| item["id"].as_i64().filter(|id| *id > 0).or_else(|| item["quality"]["id"].as_i64());
    let names = |item: &&Value| -> Vec<String> {
        match item["items"].as_array().filter(|list| !list.is_empty()) {
            Some(list) => list.iter().rev().map(|one| text(&one["quality"]["name"])).collect(),
            None => vec![text(&item["quality"]["name"])],
        }
    };
    Some(AppProfile {
        id: p["id"].as_i64()?,
        name: text(&p["name"]),
        upgrades: p["upgradeAllowed"].as_bool().unwrap_or(false),
        cutoff: p["cutoff"].as_i64().and_then(|cutoff| allowed.iter().position(|item| id_of(item) == Some(cutoff))),
        qualities: allowed.iter().map(names).collect(),
        min_score: p["minFormatScore"].as_i64().unwrap_or(0),
        cutoff_score: p["cutoffFormatScore"].as_i64().unwrap_or(0),
        scores: p["formatItems"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| Some((item["format"].as_i64()?, item["score"].as_i64().filter(|score| *score != 0)?)))
            .collect(),
        language: p["language"]["name"].as_str().filter(|name| !name.eq_ignore_ascii_case("any")).map(str::to_string),
    })
}

fn format(f: &Value) -> Option<AppFormat> {
    let condition = |c: &Value| AppCondition {
        kind: text(&c["implementation"]),
        negate: c["negate"].as_bool().unwrap_or(false),
        required: c["required"].as_bool().unwrap_or(false),
        fields: c["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|field| Some((field["name"].as_str()?.to_string(), field["value"].clone())))
            .collect(),
    };
    Some(AppFormat {
        id: f["id"].as_i64()?,
        name: text(&f["name"]),
        conditions: f["specifications"].as_array()?.iter().map(condition).collect(),
    })
}

/// None for a quality of any size.
fn size(s: &Value) -> Option<AppSize> {
    let (min, max) = (s["minSize"].as_f64().unwrap_or(0.0), s["maxSize"].as_f64().filter(|max| *max > 0.0));
    (min > 0.0 || max.is_some()).then(|| AppSize { quality: text(&s["quality"]["name"]), min, max })
}

fn names_of(kind: AppKind, n: &Value) -> AppNames {
    let (renames, folder, file) = match kind {
        AppKind::Radarr => ("renameMovies", "movieFolderFormat", "standardMovieFormat"),
        _ => ("renameEpisodes", "seriesFolderFormat", "standardEpisodeFormat"),
    };
    AppNames { renames: n[renames].as_bool().unwrap_or(false), folder: text(&n[folder]), file: text(&n[file]) }
}
