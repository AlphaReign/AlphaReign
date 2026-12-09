//! Custom formats: named sets of conditions on a release, scored per quality profile.
//!
//! A release's custom format score is the sum of the scores of every format it
//! matches. Quality still decides first; the score orders releases of the same
//! quality, and a profile can refuse releases below a minimum score.

use ar_parser::{ParsedRelease, Source};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

/// One test on a release.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    /// `release_title`, `release_group`, `source`, `resolution` or `size`.
    pub kind: String,
    /// A regular expression for the title and group kinds; a name such as `web` or `1080` for source and resolution.
    #[serde(default)]
    pub value: String,
    /// For `size`: limits in gigabytes. An absent limit is open.
    #[serde(default)]
    pub min_gb: Option<f64>,
    #[serde(default)]
    pub max_gb: Option<f64>,
    /// The condition holds when the test fails.
    #[serde(default)]
    pub negate: bool,
    /// The format only matches when this condition holds.
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFormat {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    pub conditions: Vec<Condition>,
}

enum Test {
    Title(Regex),
    Group(Regex),
    Source(Source),
    Resolution(u32),
    Size { min: f64, max: f64 },
}

struct CompiledCondition {
    test: Test,
    negate: bool,
    required: bool,
}

/// A custom format with its patterns compiled, ready to test many releases.
pub struct Compiled {
    pub id: i64,
    pub name: String,
    conditions: Vec<CompiledCondition>,
}

fn pattern(text: &str) -> Result<Regex, String> {
    if text.trim().is_empty() {
        return Err("A pattern cannot be empty.".into());
    }
    // The size limit stops a pattern that would take very long to prepare or run.
    RegexBuilder::new(text)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("“{text}” is not a valid pattern: {}", e.to_string().lines().last().unwrap_or("").trim()))
}

impl CustomFormat {
    /// Check the format and prepare it for matching.
    pub fn compile(&self) -> Result<Compiled, String> {
        if self.name.trim().is_empty() || self.name.chars().count() > 64 {
            return Err("The format name must be 1 to 64 characters.".into());
        }
        if self.conditions.is_empty() {
            return Err("A format needs at least one condition.".into());
        }
        let mut conditions = Vec::with_capacity(self.conditions.len());
        for condition in &self.conditions {
            let test = match condition.kind.as_str() {
                "release_title" => Test::Title(pattern(&condition.value)?),
                "release_group" => Test::Group(pattern(&condition.value)?),
                "source" => Test::Source(match condition.value.to_lowercase().as_str() {
                    "remux" => Source::Remux,
                    "bluray" => Source::Bluray,
                    "web" => Source::Web,
                    "hdtv" => Source::Hdtv,
                    "dvd" => Source::Dvd,
                    "cam" => Source::Cam,
                    other => {
                        return Err(format!("“{other}” is not a source. Use remux, bluray, web, hdtv, dvd or cam."));
                    }
                }),
                "resolution" => Test::Resolution(match condition.value.trim_end_matches('p') {
                    "2160" => 2160,
                    "1080" => 1080,
                    "720" => 720,
                    "480" => 480,
                    other => return Err(format!("“{other}” is not a resolution. Use 2160, 1080, 720 or 480.")),
                }),
                "size" => {
                    let (min, max) = (condition.min_gb.unwrap_or(0.0), condition.max_gb.unwrap_or(f64::INFINITY));
                    if !(min >= 0.0 && max > min) {
                        return Err("A size condition needs a maximum that is larger than its minimum.".into());
                    }
                    Test::Size { min, max }
                }
                other => return Err(format!("“{other}” is not a kind of condition.")),
            };
            conditions.push(CompiledCondition { test, negate: condition.negate, required: condition.required });
        }
        Ok(Compiled { id: self.id, name: self.name.trim().to_string(), conditions })
    }
}

impl Compiled {
    /// Whether a release matches: every required condition holds, and at least one of the
    /// others does when there are any.
    pub fn matches(&self, release_name: &str, parsed: Option<&ParsedRelease>, size_bytes: i64) -> bool {
        let holds = |condition: &CompiledCondition| {
            let result = match &condition.test {
                Test::Title(regex) => regex.is_match(release_name),
                Test::Group(regex) => {
                    parsed.and_then(|p| p.release_group.as_deref()).is_some_and(|g| regex.is_match(g))
                }
                Test::Source(source) => parsed.is_some_and(|p| p.source == *source),
                Test::Resolution(lines) => parsed.is_some_and(|p| p.resolution == Some(*lines)),
                Test::Size { min, max } => {
                    let gb = size_bytes as f64 / 1_073_741_824.0;
                    size_bytes > 0 && gb >= *min && gb <= *max
                }
            };
            result != condition.negate
        };
        let (required, optional): (Vec<_>, Vec<_>) = self.conditions.iter().partition(|c| c.required);
        required.iter().all(|c| holds(c)) && (optional.is_empty() || optional.iter().any(|c| holds(c)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_parser::parse_movie;

    fn condition(kind: &str, value: &str) -> Condition {
        Condition { kind: kind.into(), value: value.into(), min_gb: None, max_gb: None, negate: false, required: false }
    }

    fn format(conditions: Vec<Condition>) -> Compiled {
        CustomFormat { id: 1, name: "Test".into(), conditions }.compile().unwrap()
    }

    const GB: i64 = 1_073_741_824;

    #[test]
    fn each_kind_of_condition() {
        let name = "Heat.1995.1080p.BluRay.DTS-HD.x265-GOOD";
        let parsed = parse_movie(name);
        let p = parsed.as_ref();
        assert!(format(vec![condition("release_title", r"\bx265\b|hevc")]).matches(name, p, 10 * GB));
        assert!(!format(vec![condition("release_title", r"\bx264\b")]).matches(name, p, 10 * GB));
        assert!(format(vec![condition("release_group", "^(GOOD|BEST)$")]).matches(name, p, 10 * GB));
        assert!(format(vec![condition("source", "bluray")]).matches(name, p, 10 * GB));
        assert!(!format(vec![condition("source", "web")]).matches(name, p, 10 * GB));
        assert!(format(vec![condition("resolution", "1080p")]).matches(name, p, 10 * GB));

        let size = |min, max| Condition { min_gb: min, max_gb: max, ..condition("size", "") };
        assert!(format(vec![size(Some(5.0), Some(15.0))]).matches(name, p, 10 * GB));
        assert!(!format(vec![size(Some(15.0), None)]).matches(name, p, 10 * GB));
        assert!(!format(vec![size(None, Some(15.0))]).matches(name, p, 0), "an unknown size matches no size condition");
    }

    #[test]
    fn required_optional_and_negated_conditions() {
        let name = "Heat.1995.1080p.BluRay.x265-GOOD";
        let parsed = parse_movie(name);
        let p = parsed.as_ref();
        let required = |c: Condition| Condition { required: true, ..c };
        let negated = |c: Condition| Condition { negate: true, ..c };

        // Both required: both must hold.
        assert!(
            format(vec![required(condition("source", "bluray")), required(condition("resolution", "1080"))])
                .matches(name, p, GB)
        );
        assert!(
            !format(vec![required(condition("source", "bluray")), required(condition("resolution", "720"))])
                .matches(name, p, GB)
        );
        // Optional ones: any one is enough.
        assert!(format(vec![condition("source", "web"), condition("release_title", "x265")]).matches(name, p, GB));
        assert!(!format(vec![condition("source", "web"), condition("release_title", "x264")]).matches(name, p, GB));
        // Required and optional together.
        assert!(
            !format(vec![required(condition("source", "web")), condition("release_title", "x265")])
                .matches(name, p, GB)
        );
        // "Not x264" holds for an x265 release.
        assert!(format(vec![negated(condition("release_title", "x264"))]).matches(name, p, GB));
    }

    #[test]
    fn bad_formats_say_what_is_wrong() {
        let broken = |c: Vec<Condition>| {
            CustomFormat { id: 0, name: "X".into(), conditions: c }.compile().err().unwrap_or_default()
        };
        assert!(broken(vec![]).contains("at least one condition"));
        assert!(broken(vec![condition("release_title", "(unclosed")]).contains("not a valid pattern"));
        assert!(broken(vec![condition("release_title", " ")]).contains("empty"));
        assert!(broken(vec![condition("source", "vhs")]).contains("not a source"));
        assert!(broken(vec![condition("resolution", "4k")]).contains("not a resolution"));
        assert!(broken(vec![condition("colour", "red")]).contains("not a kind"));
        assert!(
            broken(vec![Condition { min_gb: Some(5.0), max_gb: Some(2.0), ..condition("size", "") }])
                .contains("maximum")
        );
        assert!(
            CustomFormat { id: 0, name: " ".into(), conditions: vec![condition("source", "web")] }.compile().is_err()
        );
    }
}
