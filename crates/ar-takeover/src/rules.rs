//! What a quality profile and a custom format of Sonarr or Radarr are in AlphaReign. Only what means the same is
//! taken over; the rest is named.

use std::collections::BTreeMap;

use ar_catalog::{QualityProfile, QualityProfileInput};
use ar_indexers::{Condition, CustomFormat};
use ar_sources::{AppCondition, AppFormat, AppKind, AppProfile, AppRules};
use serde_json::Value;

/// A profile of an app as AlphaReign would keep it.
#[derive(Debug, Clone)]
pub struct Taken {
    /// Without the scores: the formats have no ids yet.
    pub profile: QualityProfileInput,
    pub formats: Vec<(CustomFormat, i64)>,
    /// What is not in AlphaReign, each in words.
    pub missing: Vec<String>,
    /// What is a little different.
    pub notes: Vec<String>,
}

impl Taken {
    /// Whether releases could pass it: it allows something, and its least score can still be reached.
    pub fn can_be_met(&self) -> bool {
        let most: i64 = self.formats.iter().map(|(_, score)| (*score).max(0)).sum();
        !self.profile.qualities.is_empty() && most >= self.profile.min_format_score
    }

    /// Whether a profile of AlphaReign says the same.
    pub fn is(&self, ours: &QualityProfile, formats: &[CustomFormat]) -> bool {
        let target = |cutoff: &Option<String>, all: &[String]| cutoff.clone().or(all.first().cloned());
        let mut mine: Vec<(String, i64)> = formats
            .iter()
            .filter_map(|f| Some((conditions_text(f), *ours.format_scores.get(&f.id).filter(|score| **score != 0)?)))
            .collect();
        let mut theirs: Vec<(String, i64)> = self.formats.iter().map(|(f, s)| (conditions_text(f), *s)).collect();
        mine.sort();
        theirs.sort();
        self.missing.is_empty()
            && self.profile.qualities == ours.qualities
            && self.profile.upgrades_allowed == ours.upgrades_allowed
            && (!ours.upgrades_allowed
                || target(&self.profile.cutoff, &self.profile.qualities) == target(&ours.cutoff, &ours.qualities))
            && self.profile.min_format_score == ours.min_format_score
            && mine == theirs
    }
}

fn conditions_text(format: &CustomFormat) -> String {
    serde_json::to_string(&format.conditions).unwrap_or_default()
}

/// A profile in one line.
pub fn in_words(qualities: &[String], cutoff: Option<&str>, upgrades: bool, formats: usize, min_score: i64) -> String {
    let mut text = match qualities {
        [] => "No quality AlphaReign knows".to_string(),
        [first, .., last] if qualities.len() > 5 => format!("{} qualities, from {first} to {last}", qualities.len()),
        _ => qualities.join(", "),
    };
    match cutoff.or(qualities.first().map(String::as_str)).filter(|_| upgrades) {
        Some(cutoff) => text.push_str(&format!(". Better ones are looked for up to {cutoff}")),
        None => text.push_str(". No better ones are looked for"),
    }
    if formats > 0 {
        let s = if formats == 1 { "" } else { "s" };
        text.push_str(&format!(". {formats} custom format{s} with points, at least {min_score} in all"));
    }
    text.push('.');
    text
}

pub fn profile(kind: AppKind, rules: &AppRules, from: &AppProfile) -> Taken {
    let (mut missing, mut notes) = (Vec::new(), Vec::new());
    let mut qualities: Vec<String> = Vec::new();
    let mut cutoff = None;
    for (place, together) in from.qualities.iter().enumerate() {
        let mut here: Vec<&str> = Vec::new();
        for name in together {
            match quality(name) {
                Some(known) if !here.contains(&known) => here.push(known),
                Some(_) => {}
                None => missing.push(format!("the quality {name}")),
            }
        }
        here.retain(|name| !qualities.iter().any(|known| known == name));
        if here.len() > 1 {
            notes.push(format!("{} are equally good there. Here the first is the best", here.join(" and ")));
        }
        qualities.extend(here.iter().map(|name| name.to_string()));
        if from.cutoff == Some(place) {
            // The last of its group, so that none of the group is replaced by another of it.
            cutoff = qualities.last().cloned();
        }
    }
    if from.upgrades && cutoff.is_none() {
        missing.push("its cut-off, which is not one of its qualities".into());
    }
    if let Some(language) = &from.language {
        missing.push(format!(
            "the language {language} of the profile. AlphaReign has the languages of releases in Settings, and words that a library or title requires"
        ));
    }
    let mut formats = Vec::new();
    for (id, score) in &from.scores {
        let Some(app) = rules.formats.iter().find(|f| f.id == *id) else { continue };
        match format(kind, app) {
            Ok(format) => formats.push((format, (*score).clamp(-100_000, 100_000))),
            Err(why) => missing.push(format!("the custom format {} with {score} points ({why})", app.name)),
        }
    }
    if from.upgrades && from.cutoff_score > 0 && !formats.is_empty() {
        notes.push("Once the quality is right, a file is not replaced here only because of more points".into());
    }
    Taken {
        profile: QualityProfileInput {
            name: from.name.clone(),
            qualities,
            cutoff,
            upgrades_allowed: from.upgrades,
            min_format_score: from.min_score.clamp(-100_000, 100_000),
            format_scores: BTreeMap::new(),
        },
        formats,
        missing,
        notes,
    }
}

/// A quality of Sonarr or Radarr as AlphaReign names it.
pub fn quality(name: &str) -> Option<&'static str> {
    Some(match name {
        "Remux-2160p" | "Bluray-2160p Remux" => "Remux-2160p",
        "Bluray-2160p" => "Bluray-2160p",
        "WEBDL-2160p" | "WEBRip-2160p" => "WEB-2160p",
        "HDTV-2160p" => "HDTV-2160p",
        "Remux-1080p" | "Bluray-1080p Remux" => "Remux-1080p",
        "Bluray-1080p" => "Bluray-1080p",
        "WEBDL-1080p" | "WEBRip-1080p" => "WEB-1080p",
        "HDTV-1080p" => "HDTV-1080p",
        "Bluray-720p" => "Bluray-720p",
        "WEBDL-720p" | "WEBRip-720p" => "WEB-720p",
        "HDTV-720p" => "HDTV-720p",
        "Bluray-576p" | "Bluray-480p" => "Bluray-480p",
        "WEBDL-480p" | "WEBRip-480p" => "WEB-480p",
        "DVD" | "DVD-R" => "DVD",
        "SDTV" => "SDTV",
        "Raw-HD" => "Raw-HD",
        "BR-DISK" => "BR-DISK",
        "CAM" | "TELESYNC" | "TELECINE" | "DVDSCR" | "WORKPRINT" => "CAM",
        "Unknown" => "Unknown",
        _ => return None,
    })
}

/// A custom format, or why it cannot be taken over whole.
///
/// There, conditions of one kind belong together: every required one must hold, or when none is required any one of
/// them; and each kind must hold. Here every required condition must hold, and any one of the others.
pub fn format(kind: AppKind, from: &AppFormat) -> Result<CustomFormat, String> {
    let mut by_kind: BTreeMap<&str, Vec<&AppCondition>> = BTreeMap::new();
    for condition in &from.conditions {
        by_kind.entry(&condition.kind).or_default().push(condition);
    }
    let mut out: Vec<Condition> = Vec::new();
    let mut any_of: Option<Vec<Condition>> = None;
    let mut one_of = |list: Vec<Condition>| match any_of.replace(list) {
        None => Ok(()),
        Some(_) => Err("it asks for one of several things more than once".to_string()),
    };
    for (_, conditions) in by_kind {
        let required: Vec<&AppCondition> = match conditions.iter().filter(|c| c.required).copied().collect::<Vec<_>>() {
            none if none.is_empty() && conditions.len() == 1 => conditions.clone(),
            some => some,
        };
        let conditions = if required.is_empty() { &conditions } else { &required };
        webs_belong_together(kind, conditions)?;
        if required.is_empty() {
            let mut list: Vec<Condition> = Vec::new();
            for condition in conditions {
                let tests = tests(kind, condition)?;
                if condition.negate && tests.len() > 1 {
                    return Err("it asks for one of several things more than once".into());
                }
                for test in tests {
                    if !list.contains(&test) {
                        list.push(test);
                    }
                }
            }
            one_of(list)?;
            continue;
        }
        for condition in conditions {
            let tests = tests(kind, condition)?;
            if tests.len() == 1 || condition.negate {
                for test in tests {
                    let test = Condition { required: true, ..test };
                    if !out.contains(&test) {
                        out.push(test);
                    }
                }
            } else {
                one_of(tests)?;
            }
        }
    }
    match any_of {
        // One alone must hold.
        Some(list) if list.len() == 1 => out.extend(list.into_iter().map(|c| Condition { required: true, ..c })),
        Some(list) => out.extend(list),
        None => {}
    }
    let format = CustomFormat { id: 0, name: from.name.chars().take(64).collect(), conditions: out };
    format.compile().map_err(|_| "its pattern is written in a way AlphaReign does not read".to_string())?;
    Ok(format)
}

const WEB: &str = "web";
const WEB_RIP: &str = "web rip";

/// AlphaReign does not tell a WEB-DL from a WEBRip, so a format may only ask for both.
fn webs_belong_together(kind: AppKind, conditions: &[&AppCondition]) -> Result<(), String> {
    let has = |which: &str| {
        conditions.iter().any(|c| c.kind == "SourceSpecification" && source(kind, number(c)).contains(&which))
    };
    if has(WEB) != has(WEB_RIP) { Err("it tells WEB-DL from WEBRip".into()) } else { Ok(()) }
}

fn number(condition: &AppCondition) -> i64 {
    condition.fields.get("value").and_then(Value::as_i64).unwrap_or(-1)
}

/// The sources behind the number of a source condition.
fn source(kind: AppKind, value: i64) -> &'static [&'static str] {
    match (kind, value) {
        (AppKind::Sonarr, 1) | (AppKind::Radarr, 6) => &["hdtv"],
        (AppKind::Sonarr, 3) | (AppKind::Radarr, 7) => &[WEB],
        (AppKind::Sonarr, 4) | (AppKind::Radarr, 8) => &[WEB_RIP],
        (_, 5) => &["dvd"],
        (AppKind::Sonarr, 6) => &["bluray"],
        (AppKind::Sonarr, 7) => &["remux"],
        // A remux is a Blu-ray there, and told apart by its modifier.
        (AppKind::Radarr, 9) => &["bluray", "remux"],
        (AppKind::Radarr, 1..=4) => &["cam"],
        _ => &[],
    }
}

/// The tests of which one must hold for a condition, or of which none may when it is negated.
fn tests(kind: AppKind, from: &AppCondition) -> Result<Vec<Condition>, String> {
    let test = |kind: &str, value: &str| Condition {
        kind: kind.into(),
        value: value.into(),
        min_gb: None,
        max_gb: None,
        negate: from.negate,
        required: false,
    };
    let text = || from.fields.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
    let gb = |name: &str| from.fields.get(name).and_then(Value::as_f64);
    Ok(match from.kind.as_str() {
        "ReleaseTitleSpecification" => vec![test("release_title", &text())],
        "ReleaseGroupSpecification" => vec![test("release_group", &text())],
        "SourceSpecification" => {
            let found = source(kind, number(from));
            if found.is_empty() || (kind == AppKind::Radarr && (1..=4).contains(&number(from))) {
                return Err("its source is not told apart in AlphaReign".into());
            }
            found.iter().map(|name| test("source", if *name == WEB_RIP { WEB } else { name })).collect()
        }
        "QualityModifierSpecification" if number(from) == 5 => vec![test("source", "remux")],
        "ResolutionSpecification" => match number(from) {
            lines @ (480 | 720 | 1080 | 2160) => vec![test("resolution", &lines.to_string())],
            _ => return Err("its resolution is not told apart in AlphaReign".into()),
        },
        "SizeSpecification" => vec![Condition {
            min_gb: gb("min").filter(|min| *min > 0.0),
            max_gb: gb("max").filter(|max| *max > 0.0),
            ..test("size", "")
        }],
        other => {
            let what = other.trim_end_matches("Specification");
            return Err(format!("AlphaReign has no condition on {}", spaced(what)));
        }
    })
}

/// "IndexerFlag" as "indexer flag".
fn spaced(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push(' ');
        }
        out.extend(c.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn condition(kind: &str, value: Value, required: bool, negate: bool) -> AppCondition {
        AppCondition {
            kind: format!("{kind}Specification"),
            required,
            negate,
            fields: [("value".to_string(), value)].into(),
        }
    }

    fn taken(kind: AppKind, conditions: Vec<AppCondition>) -> Result<Vec<String>, String> {
        let format = format(kind, &AppFormat { id: 1, name: "Made up".into(), conditions })?;
        Ok(format
            .conditions
            .iter()
            .map(|c| {
                let (must, not) = (if c.required { "must " } else { "" }, if c.negate { "not " } else { "" });
                format!("{must}{not}{}", c.value)
            })
            .collect())
    }

    #[test]
    fn conditions_of_one_kind_belong_together() {
        let (title, group) = ("ReleaseTitle", "ReleaseGroup");
        // Any of two words, and the group.
        let list = vec![
            condition(title, json!("x265"), false, false),
            condition(title, json!("hevc"), false, false),
            condition(group, json!("^GOOD$"), false, false),
        ];
        assert_eq!(taken(AppKind::Sonarr, list).unwrap(), ["must ^GOOD$", "x265", "hevc"]);
        // Where one is required, the others of its kind count nothing.
        let list = vec![condition(title, json!("x265"), true, false), condition(title, json!("hevc"), false, false)];
        assert_eq!(taken(AppKind::Sonarr, list).unwrap(), ["must x265"]);
        // One of two, twice: AlphaReign has one such choice.
        let list = ["a", "b"].into_iter().flat_map(|word| {
            [condition(title, json!(word), false, false), condition(group, json!(word), false, false)]
        });
        assert!(taken(AppKind::Sonarr, list.collect()).unwrap_err().contains("more than once"));
    }

    #[test]
    fn a_source_is_taken_over_when_it_is_the_same_here() {
        let source = |value: i64| condition("Source", json!(value), false, false);
        assert_eq!(taken(AppKind::Sonarr, vec![source(7)]).unwrap(), ["must remux"]);
        assert_eq!(taken(AppKind::Radarr, vec![source(9)]).unwrap(), ["bluray", "remux"]);
        let not_bluray = condition("Source", json!(9), false, true);
        assert_eq!(taken(AppKind::Radarr, vec![not_bluray]).unwrap(), ["must not bluray", "must not remux"]);
        assert_eq!(taken(AppKind::Sonarr, vec![source(3), source(4)]).unwrap(), ["must web"]);
        assert!(taken(AppKind::Sonarr, vec![source(3)]).unwrap_err().contains("WEBRip"));
        let remux = condition("QualityModifier", json!(5), true, false);
        assert_eq!(taken(AppKind::Radarr, vec![remux]).unwrap(), ["must remux"]);
    }

    #[test]
    fn what_has_no_counterpart_says_so() {
        let of = |kind: &str, value: Value| taken(AppKind::Radarr, vec![condition(kind, value, false, false)]);
        assert!(of("IndexerFlag", json!(1)).unwrap_err().contains("indexer flag"));
        assert!(of("Language", json!(1)).unwrap_err().contains("language"));
        assert!(of("ReleaseTitle", json!("(?<!a)b")).unwrap_err().contains("pattern"));
        assert!(of("Resolution", json!(576)).is_err());
    }

    #[test]
    fn a_group_of_qualities_keeps_its_cut_off() {
        let rules = AppRules::default();
        let group = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let from = AppProfile {
            name: "HD".into(),
            upgrades: true,
            cutoff: Some(1),
            qualities: vec![
                group(&["Bluray-1080p Remux"]),
                group(&["Bluray-1080p", "WEBDL-1080p", "WEBRip-1080p"]),
                group(&["HDTV-1080p"]),
                group(&["Strange-900p"]),
            ],
            ..Default::default()
        };
        let taken = profile(AppKind::Sonarr, &rules, &from);
        assert_eq!(taken.profile.qualities, ["Remux-1080p", "Bluray-1080p", "WEB-1080p", "HDTV-1080p"]);
        assert_eq!(taken.profile.cutoff.as_deref(), Some("WEB-1080p"));
        assert_eq!(taken.missing, ["the quality Strange-900p"]);
        assert_eq!(taken.notes.len(), 1);
        assert!(taken.can_be_met());
        let needs_points = AppProfile { min_score: 10, ..from };
        assert!(!profile(AppKind::Sonarr, &rules, &needs_points).can_be_met());
    }
}
