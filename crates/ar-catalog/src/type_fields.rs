//! The settings of a library's type as an app draws them: what each is called, which values it may have, and whether it
//! may be left to the setting made for the whole app. The values are checked in [`TypeSettings::for_kind`].

use serde::Serialize;
use serde_json::{Value, json};

use crate::DUAL_AUDIO_CHOICES;

/// One of them, in the shape of a setting (docs/streaming/admin.md, chapter 6).
#[derive(Debug, Clone, Serialize)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    /// `bool`, `int` or `text`.
    pub kind: &'static str,
    pub min: Option<i64>,
    pub max: Option<i64>,
    /// `list`: words with commas between.
    pub format: Option<&'static str>,
    pub choices: Option<Vec<Value>>,
    /// The value of a library where nothing was chosen.
    pub default: Value,
    /// The setting for the whole app that counts while this is null. None: this one cannot be null.
    pub setting: Option<&'static str>,
}

/// The fields a library of this kind has, in the order to show. Empty for a kind there is not.
pub fn fields(kind: &str) -> Vec<Field> {
    let named = |all: &[(&str, &str)]| all.iter().map(|(v, l)| json!({"value": v, "label": l})).collect::<Vec<_>>();
    let field = |key, label, help, kind| Field {
        key,
        label,
        help,
        kind,
        min: None,
        max: None,
        format: None,
        choices: None,
        default: Value::Null,
        setting: None,
    };
    let largest = |label, setting| Field {
        min: Some(0),
        max: Some(1000),
        setting: Some(setting),
        ..field("maxGb", label, "A larger release is not taken. 0 is no limit for this library.", "int")
    };
    match kind {
        "movie" => vec![
            Field {
                min: Some(0),
                max: Some(365),
                setting: Some("movies.search_after_days"),
                ..field(
                    "searchAfterDays",
                    "Days to wait after a movie comes out",
                    "A movie is not searched for before this many days after its release.",
                    "int",
                )
            },
            largest("Largest movie (GB)", "releases.max_movie_gb"),
        ],
        "series" => vec![largest("Largest episode (GB)", "releases.max_episode_gb")],
        "anime" => vec![
            Field {
                choices: Some(named(DUAL_AUDIO_CHOICES)),
                default: json!("any"),
                ..field(
                    "dualAudio",
                    "Dual audio",
                    "Releases that have the dub beside the original sound: named Dual Audio, Multi Audio, Dual or Dubbed. Preferred, they go before everything else this library prefers.",
                    "text",
                )
            },
            Field {
                default: json!(true),
                ..field(
                    "anidb",
                    "Ask AniDB about the files",
                    "AniDB tells which anime, episode and group a file is, by its content. It also needs your AniDB account in the settings.",
                    "bool",
                )
            },
            Field {
                default: json!(true),
                ..field(
                    "absoluteNumbers",
                    "Search by absolute number",
                    "Also look for the number counted from the first episode, as in “Show - 37”. Turn it off for anime that is released with seasons, as in S02E12.",
                    "bool",
                )
            },
            largest("Largest episode (GB)", "releases.max_episode_gb"),
        ],
        "music" => vec![
            Field {
                max: Some(100),
                format: Some("list"),
                choices: ar_db::settings::choices("music.album_kinds").map(named),
                setting: Some("music.album_kinds"),
                ..field(
                    "albumKinds",
                    "Kinds of albums to list",
                    "An album is listed when every kind it has is chosen here. Press Refresh on an artist to apply a change.",
                    "text",
                )
            },
            Field {
                setting: Some("music.check_complete"),
                ..field(
                    "checkComplete",
                    "Refuse an album with tracks missing",
                    "A download with fewer tracks than the album has is not taken.",
                    "bool",
                )
            },
            Field {
                setting: Some("music.write_tags"),
                ..field(
                    "writeTags",
                    "Write tags in new albums",
                    "The artist, the album name and the year are written in the sound files.",
                    "bool",
                )
            },
        ],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TypeSettings;

    /// The settings with this one value, checked for the kind, or why not.
    fn saved(kind: &str, key: &str, value: Value) -> Result<Value, String> {
        let asked: TypeSettings = serde_json::from_value(json!({key: value})).map_err(|e| e.to_string())?;
        asked.for_kind(kind).map(|kept| serde_json::to_value(kept).unwrap()[key].clone()).map_err(|e| e.to_string())
    }

    #[test]
    fn every_field_takes_what_it_says_and_nothing_else() {
        for kind in ["movie", "series", "anime", "music"] {
            let all = fields(kind);
            assert!(!all.is_empty());
            for f in &all {
                let key = f.key;
                let takes = |value: Value| assert_eq!(saved(kind, key, value.clone()), Ok(value), "{kind} {key}");
                let refuses = |value: Value| assert!(saved(kind, key, value.clone()).is_err(), "{kind} {key} {value}");
                assert_eq!(serde_json::to_value(TypeSettings::default()).unwrap()[key], f.default, "{kind} {key}");
                match f.setting {
                    Some(setting) => {
                        takes(Value::Null);
                        let known = ar_db::settings::definitions().iter().find(|d| d.key == setting).expect(setting);
                        assert_eq!(serde_json::to_value(known.kind).unwrap(), f.kind, "{key} is as its setting");
                    }
                    None => refuses(Value::Null),
                }
                match f.kind {
                    "bool" => {
                        takes(json!(true));
                        takes(json!(false));
                        refuses(json!("yes"));
                    }
                    "int" => {
                        let (min, max) = (f.min.unwrap(), f.max.unwrap());
                        takes(json!(min));
                        takes(json!(max));
                        refuses(json!(min - 1));
                        refuses(json!(max + 1));
                    }
                    _ => {
                        for choice in f.choices.as_ref().expect("a text has choices") {
                            takes(choice["value"].clone());
                        }
                        match f.format {
                            Some("list") => {
                                takes(json!("album, ep"));
                                refuses(json!("x".repeat(101)));
                            }
                            _ => refuses(json!("sometimes")),
                        }
                    }
                }
            }
            // And none is left out: whatever a library of this kind keeps is there.
            let other = json!({"dualAudio": "prefer", "anidb": false, "absoluteNumbers": false, "searchAfterDays": 3, "maxGb": 4,
                "albumKinds": "ep", "checkComplete": false, "writeTags": false});
            let kept = serde_json::from_value::<TypeSettings>(other.clone()).unwrap().for_kind(kind).unwrap();
            let kept = serde_json::to_value(kept).unwrap();
            let changed =
                other.as_object().unwrap().iter().filter(|(k, v)| &kept[k.as_str()] == *v).map(|(k, _)| k.as_str());
            let named: std::collections::BTreeSet<_> = all.iter().map(|f| f.key).collect();
            assert_eq!(changed.collect::<std::collections::BTreeSet<_>>(), named, "{kind}");
        }
        assert!(fields("radio").is_empty());
    }
}
