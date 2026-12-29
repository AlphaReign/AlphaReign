//! TheIntroDB: where openings, recaps, credits and previews are, as its users noted it. It is asked only
//! when an admin switched that on, as it learns which films and episodes are here.

use std::time::Duration;

use serde::Deserialize;

use crate::{SourceError, SourceResult};

const BASE: &str = "https://api.theintrodb.org/v4";

pub struct TheIntroDb {
    http: reqwest::Client,
    base: String,
}

/// A part of a film or an episode, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub kind: &'static str,
    pub start: f64,
    pub end: f64,
}

/// What it said.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Empty when it knows nothing.
    Parts(Vec<Part>),
    /// Asked too often: not again before this long.
    Later(Duration),
}

/// Null at the start: from the beginning. Null at the end: to the end.
#[derive(Deserialize)]
struct Segment {
    start_ms: Option<f64>,
    end_ms: Option<f64>,
}

#[derive(Deserialize)]
struct Media {
    #[serde(default)]
    recap: Vec<Segment>,
    #[serde(default)]
    intro: Vec<Segment>,
    #[serde(default)]
    credits: Vec<Segment>,
    #[serde(default)]
    preview: Vec<Segment>,
}

impl Default for TheIntroDb {
    fn default() -> Self {
        Self::with_base(BASE)
    }
}

impl TheIntroDb {
    pub fn with_base(base: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        TheIntroDb { http, base: base.trim_end_matches('/').to_string() }
    }

    /// The parts of a film, or of an episode (season and number), `duration` seconds long.
    pub async fn parts(&self, tmdb_id: i64, episode: Option<(i64, i64)>, duration: f64) -> SourceResult<Answer> {
        let mut query = vec![("tmdb_id", tmdb_id.to_string())];
        if let Some((season, number)) = episode {
            query.extend([("season", season.to_string()), ("episode", number.to_string())]);
        }
        query.push(("duration_ms", ((duration * 1000.0).round().max(0.0) as i64).to_string()));
        let asked = self.http.get(format!("{}/media", self.base)).query(&query).send().await;
        let answer = asked.map_err(|e| SourceError::Unreachable(e.without_url().to_string()))?;
        match answer.status().as_u16() {
            404 => return Ok(Answer::Parts(Vec::new())),
            429 => {
                let wait = answer.headers().get("Retry-After").and_then(|v| v.to_str().ok()?.parse().ok());
                return Ok(Answer::Later(Duration::from_secs(wait.unwrap_or(3600).clamp(60, 86_400))));
            }
            status if !(200..300).contains(&status) => {
                return Err(SourceError::Unreachable(format!("TheIntroDB answered {status}")));
            }
            _ => {}
        }
        let media: Media = answer.json().await.map_err(|e| SourceError::BadAnswer(e.without_url().to_string()))?;
        let mut out = Vec::new();
        for (kind, list) in
            [("recap", media.recap), ("intro", media.intro), ("credits", media.credits), ("preview", media.preview)]
        {
            for s in list {
                let (start, end) = (s.start_ms.unwrap_or(0.0) / 1000.0, s.end_ms.map_or(duration, |ms| ms / 1000.0));
                if start >= 0.0 && end > start && end <= duration + 5.0 {
                    out.push(Part { kind, start, end: end.min(duration) });
                }
            }
        }
        Ok(Answer::Parts(out))
    }
}
