//! The subtitles and the sound a person chose for a show, and the tracks that fit them best in another file. Kept as
//! language and kind, never as the number of a track. The contract is in docs/streaming/api.md, "Subtitles and
//! sound that hold for the whole show".

use ar_db::DbError;
use ar_db::rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::facts::{MediaFacts, Stream};
use crate::{Error, Result, StartRequest, Streaming, labels, plan};

pub const SUBTITLE_KINDS: [&str; 3] = ["full", "forced", "hearing_impaired"];
pub const AUDIO_KINDS: [&str; 3] = ["main", "commentary", "described"];

/// The words of a title, in small letters.
fn words(title: Option<&str>) -> Vec<String> {
    let title = title.unwrap_or_default().to_lowercase();
    title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// What a track is, from the file's marks and its title.
pub fn kind(track: &Stream) -> &'static str {
    let words = words(track.title.as_deref());
    let says = |any: &[&str]| words.iter().any(|w| any.contains(&w.as_str()));
    if track.kind == "audio" {
        return match () {
            () if says(&["commentary"]) => "commentary",
            () if says(&["descriptive", "description", "described", "descriptions"]) => "described",
            () => "main",
        };
    }
    // Many files mark a whole translation as forced, or name one "Dialogue and signs": the title knows better.
    let whole = says(&["full", "dialogue", "dialog", "dialogues"]);
    if !whole && (track.forced || says(&["sign", "signs", "songs", "forced"])) {
        "forced"
    } else if track.hearing_impaired
        || says(&["sdh", "cc", "hoh"])
        || words.windows(2).any(|w| w == ["hearing", "impaired"])
    {
        "hearing_impaired"
    } else {
        "full"
    }
}

/// What a person wants of a track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wanted {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub kind: String,
    /// Only decides between two that are alike otherwise.
    #[serde(default)]
    pub title: Option<String>,
}

impl Wanted {
    /// As it is kept: a kind that is known, and no more text than a track has.
    pub fn checked(mut self, kinds: &[&str]) -> Result<Self> {
        if self.kind.is_empty() {
            self.kind = kinds[0].to_string();
        }
        if !kinds.contains(&self.kind.as_str()) {
            return Err(Error::Invalid(format!("The kind of a track is {}.", kinds.join(", "))));
        }
        let short = |t: Option<String>, most: usize| {
            t.map(|t| t.trim().chars().take(most).collect::<String>()).filter(|t| !t.is_empty())
        };
        self.language = short(self.language, 35).filter(|l| l != "und");
        self.title = short(self.title, 200);
        Ok(self)
    }
}

/// A choice of subtitles: none, or what they are. None is a choice like any other.
#[derive(Debug, Clone, PartialEq)]
pub enum Subtitles {
    Off,
    Wanted(Wanted),
}

impl Serialize for Subtitles {
    fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Subtitles::Off => to.serialize_str("off"),
            Subtitles::Wanted(w) => w.serialize(to),
        }
    }
}

impl Subtitles {
    /// From the words of a client or the table; `"off"` or what is wanted.
    pub fn read(value: &Value) -> Result<Self> {
        if value.as_str() == Some("off") {
            return Ok(Subtitles::Off);
        }
        let wanted: Wanted = serde_json::from_value(value.clone())
            .map_err(|_| Error::Invalid("Subtitles are off, or a language and a kind.".into()))?;
        Ok(Subtitles::Wanted(wanted.checked(&SUBTITLE_KINDS)?))
    }
}

/// A sound, from the words of a client or the table.
pub fn read_sound(value: &Value) -> Result<Wanted> {
    let wanted: Wanted = serde_json::from_value(value.clone())
        .map_err(|_| Error::Invalid("A sound is a language and a kind.".into()))?;
    wanted.checked(&AUDIO_KINDS)
}

/// What is kept for a title.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub title_id: i64,
    pub subtitle: Option<Subtitles>,
    pub audio: Option<Wanted>,
    pub updated_at: i64,
}

/// A change of what is kept: of each, `Some(None)` forgets it and `None` leaves it.
#[derive(Debug, Clone, Default)]
pub struct Change {
    pub subtitle: Option<Option<Subtitles>>,
    pub audio: Option<Option<Wanted>>,
    /// When it was made; one older than what is kept changes nothing.
    pub at: Option<i64>,
}

/// A person's settings for all shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    pub forgets: bool,
    pub subtitle: Option<Subtitles>,
    pub audio: Option<Wanted>,
}

/// How a track of this play came about.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Picked<W> {
    pub wanted: W,
    /// `show` or `default`.
    pub from: &'static str,
    /// exact, language, none or off.
    #[serde(rename = "match")]
    pub fits: &'static str,
    pub track: Option<u32>,
}

/// What a start says about the choice; see the contract.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub subtitle: Option<Picked<Subtitles>>,
    pub audio: Option<Picked<Wanted>>,
    pub message: Option<String>,
}

fn same_language(a: Option<&str>, b: Option<&str>) -> bool {
    let main = |l: &str| {
        let known =
            ar_parser::language::track_language(l).or_else(|| labels::bcp47(l)).unwrap_or_else(|| l.to_string());
        known.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase()
    };
    match (a, b) {
        (Some(a), Some(b)) => main(a) == main(b),
        (None, None) => true,
        _ => false,
    }
}

/// How far the kind of a track is from the one wanted; None: never in its place.
fn distance(wanted: &str, is: &str) -> Option<u8> {
    Some(match (wanted, is) {
        (w, i) if w == i => 0,
        ("full", "hearing_impaired") | ("hearing_impaired" | "forced", "full") => 1,
        ("forced", "hearing_impaired") => 2,
        ("full" | "hearing_impaired", "forced") => 3,
        // Somebody talking over the film is no stand-in for its sound; the sound is one for them.
        ("commentary" | "described", "main") => 1,
        _ => return None,
    })
}

/// The best sound: of its language and kind, the same title, then what the server takes by itself.
pub fn sound(facts: &MediaFacts, profile: &plan::Profile, wanted: &Wanted) -> Option<(u32, bool)> {
    let usual = plan::pick_audio(facts, profile);
    let atmos = |a: &Stream| a.atmos && profile.audio.iter().any(|s| s.atmos && s.codec == a.codec);
    let fits = |a: &&Stream| same_language(a.language.as_deref(), wanted.language.as_deref());
    let found = facts.audio().filter(fits).filter_map(|a| Some((distance(&wanted.kind, kind(a))?, a)));
    let titled = |a: &Stream| wanted.title.is_some() && a.title == wanted.title;
    let best = found.min_by_key(|(far, a)| (*far, !titled(a), !atmos(a), Some(a.index) != usual, !a.default))?;
    Some((best.1.index, best.0 == 0))
}

/// The best subtitles, and whether the kind is the one wanted. `burn`: one that must be drawn into the picture may
/// be taken when there is none the device shows besides signs.
pub fn subtitles(facts: &MediaFacts, profile: &plan::Profile, wanted: &Wanted, burn: bool) -> Option<(u32, bool)> {
    let fits = |s: &&Stream| same_language(s.language.as_deref(), wanted.language.as_deref());
    let found = facts.subtitles().filter(fits).filter_map(|s| {
        let far = distance(&wanted.kind, kind(s))?;
        let drawn = plan::must_be_burned(&s.codec, profile);
        // Signs in place of a whole translation are the last resort, after one that must be converted.
        (!drawn || burn).then_some(((far == 3, drawn, far), s))
    });
    let titled = |s: &Stream| wanted.title.is_some() && s.title == wanted.title;
    let tagged = |s: &Stream| s.language == wanted.language;
    let best = found.min_by_key(|(far, s)| (*far, !tagged(s), !titled(s), !s.default))?;
    Some((best.1.index, best.0.2 == 0))
}

/// "English", or None when the file did not say or nobody knows the code.
fn language_name(wanted: &Wanted) -> Option<&'static str> {
    labels::english_name(wanted.language.as_deref()?)
}

/// `is`: the kind of the track that was found.
fn about_subtitles(wanted: &Wanted, is: Option<&str>, cannot: Option<&str>) -> Option<String> {
    let name = language_name(wanted).map(|n| format!("{n} ")).unwrap_or_default();
    Some(match (is, cannot) {
        (None, Some(why)) => format!("The {name}subtitles are not shown: {why}"),
        (None, None) if name.is_empty() => "This file does not have the subtitles you chose.".into(),
        (None, None) => format!("This file has no {name}subtitles."),
        (Some(is), _) if is == wanted.kind => return None,
        // Those for the hard of hearing have every line too.
        (Some("hearing_impaired"), _) if wanted.kind == "full" => return None,
        (Some(_), _) => {
            let what = match wanted.kind.as_str() {
                "forced" => "only for signs",
                "hearing_impaired" => "for the hard of hearing",
                _ => "with every line",
            };
            format!("This file has no {name}subtitles {what}. Other {name}subtitles are shown.")
        }
    })
}

const BUSY: &str = "the server cannot convert the picture for them now.";
const NEEDS_CONVERTING: &str =
    "the picture would have to be converted for them. Choose them in the menu to see them all the same.";

impl Streaming {
    fn saved_settings(&self, user_id: i64) -> Result<Settings> {
        let conn = self.db().read()?;
        let text: Option<String> = conn
            .query_row("SELECT preferences FROM user WHERE id = ?1", [user_id], |r| r.get(0))
            .optional()
            .map_err(DbError::from)?;
        let saved: Value = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let tracks = &saved["tracks"];
        Ok(Settings {
            forgets: tracks["remember"].as_bool() == Some(false),
            subtitle: Subtitles::read(&tracks["subtitle"]).ok(),
            audio: read_sound(&tracks["audio"]).ok(),
        })
    }

    /// Whether this person's choices are kept for each show.
    pub fn remembers(&self, user_id: i64) -> Result<bool> {
        Ok(!self.saved_settings(user_id)?.forgets)
    }

    /// Everything a person chose, by title, or for one title.
    pub fn kept_choices(&self, user_id: i64, title_id: Option<i64>) -> Result<Vec<Kept>> {
        let conn = self.db().read()?;
        let sql = "SELECT title_id, subtitle, audio, max(subtitle_at, audio_at) FROM track_choice
                    WHERE user_id = ?1 AND (?2 IS NULL OR title_id = ?2)
                      AND (subtitle IS NOT NULL OR audio IS NOT NULL) ORDER BY title_id";
        let mut stmt = conn.prepare(sql).map_err(DbError::from)?;
        let value = |t: Option<String>| t.and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
        let rows = stmt.query_map(params![user_id, title_id], |r| {
            Ok(Kept {
                title_id: r.get(0)?,
                subtitle: Subtitles::read(&value(r.get(1)?)).ok(),
                audio: read_sound(&value(r.get(2)?)).ok(),
                updated_at: r.get(3)?,
            })
        });
        Ok(rows.map_err(DbError::from)?.collect::<ar_db::rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// Keep what a person chose, unless they switched that off. What is kept afterwards.
    pub fn choose_tracks(&self, user_id: i64, title_id: i64, change: Change) -> Result<Kept> {
        if self.remembers(user_id)? {
            let now = ar_db::now();
            // A clock that is ahead must not win over every later choice.
            let at = change.at.map_or(now, |at| at.min(now));
            let conn = self.db().write();
            let text = |v: serde_json::Result<String>| v.map_err(|e| Error::Io(e.to_string()));
            let keep = |column: &str, value: Option<String>| -> Result<()> {
                let sql = format!(
                    "INSERT INTO track_choice (user_id, title_id, {column}, {column}_at) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (user_id, title_id) DO UPDATE SET {column} = excluded.{column}, {column}_at = excluded.{column}_at
                      WHERE excluded.{column}_at >= {column}_at"
                );
                conn.execute(&sql, params![user_id, title_id, value, at]).map_err(DbError::from)?;
                Ok(())
            };
            if let Some(subtitle) = change.subtitle {
                keep("subtitle", subtitle.map(|s| text(serde_json::to_string(&s))).transpose()?)?;
            }
            if let Some(audio) = change.audio {
                keep("audio", audio.map(|a| text(serde_json::to_string(&a))).transpose()?)?;
            }
        }
        let kept = self.kept_choices(user_id, Some(title_id))?.pop();
        Ok(kept.unwrap_or(Kept { title_id, ..Default::default() }))
    }

    /// A start with `remembered`: with the numbers of the tracks that fit, as `facts` (an original) has them. What
    /// the client named itself stays.
    pub(crate) fn with_chosen(
        &self,
        user_id: i64,
        request: &StartRequest,
        facts: &MediaFacts,
    ) -> Result<(StartRequest, Choice)> {
        let settings = self.saved_settings(user_id)?;
        let kept = match self.title_of(request.item_id)?.filter(|_| !settings.forgets) {
            Some(title) => self.kept_choices(user_id, Some(title))?.pop().unwrap_or_default(),
            None => Kept::default(),
        };
        let (mut request, mut choice, mut said) = (request.clone(), Choice::default(), Vec::new());
        let sound_wanted = kept.audio.map(|a| (a, "show")).or(settings.audio.map(|a| (a, "default")));
        if let Some((wanted, from)) = sound_wanted.filter(|_| request.audio_track.is_none()) {
            let found = sound(facts, &request.profile, &wanted);
            let fits = found.map_or("none", |(_, exact)| if exact { "exact" } else { "language" });
            request.audio_track = found.map(|f| f.0);
            if from == "show" && found.is_none() {
                said.push(match language_name(&wanted) {
                    Some(name) => format!("This file has no {name} sound."),
                    None => "This file does not have the sound you chose.".into(),
                });
            }
            choice.audio = Some(Picked { wanted, from, fits, track: request.audio_track });
        }
        let subtitles_wanted = kept.subtitle.map(|s| (s, "show")).or(settings.subtitle.map(|s| (s, "default")));
        if let Some((chosen, from)) = subtitles_wanted.filter(|_| request.subtitle_track.is_none()) {
            let (fits, track) = match &chosen {
                Subtitles::Off => ("off", None),
                Subtitles::Wanted(wanted) => {
                    let may_burn = from == "show" && !request.without_burning;
                    let found = subtitles(facts, &request.profile, wanted, may_burn);
                    let fits = found.map_or("none", |(_, exact)| if exact { "exact" } else { "language" });
                    let cannot = subtitles(facts, &request.profile, wanted, true)
                        .filter(|_| found.is_none())
                        .map(|_| if from == "show" { BUSY } else { NEEDS_CONVERTING });
                    // Who chose nothing for this show is not told about every film that lacks a language.
                    if from == "show" || cannot.is_some() {
                        let is = found.and_then(|(n, _)| facts.subtitles().find(|s| s.index == n)).map(kind);
                        said.extend(about_subtitles(wanted, is, cannot));
                    }
                    (fits, found.map(|f| f.0))
                }
            };
            request.subtitle_track = track;
            choice.subtitle = Some(Picked { wanted: chosen, from, fits, track });
        }
        choice.message = (!said.is_empty()).then(|| said.join(" "));
        Ok((request, choice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Started, facts};
    use ar_db::{Db, Settings};
    use serde_json::json;
    use std::sync::Arc;

    fn track(index: u32, kind: &str, codec: &str, language: &str, title: &str) -> Stream {
        let text = |t: &str| (!t.is_empty()).then(|| t.to_string());
        Stream {
            index,
            kind: kind.into(),
            codec: codec.into(),
            language: text(language),
            title: text(title),
            channels: (kind == "audio").then_some(2),
            ..Default::default()
        }
    }

    fn file(tracks: Vec<Stream>) -> MediaFacts {
        let video = Stream {
            kind: "video".into(),
            codec: "h264".into(),
            bit_depth: Some(8),
            width: Some(1280),
            height: Some(720),
            ..Default::default()
        };
        let mut streams = vec![video];
        streams.extend(tracks);
        MediaFacts { container: "matroska".into(), duration: 600.0, streams, ..Default::default() }
    }

    fn wanted(language: &str, kind: &str, title: &str) -> Wanted {
        let text = |t: &str| (!t.is_empty()).then(|| t.to_string());
        Wanted { language: text(language), kind: kind.into(), title: text(title) }
    }

    /// Draws styled ones itself, and no pictures.
    fn browser() -> plan::Profile {
        serde_json::from_value(json!({
            "containers": ["mp4"], "video": [{"codec": "h264", "bitDepth": [8]}],
            "audio": [{"codec": "aac", "maxChannels": 2}], "subtitles": {"text": ["webvtt"], "styled": ["ass"], "image": []}
        }))
        .unwrap()
    }

    #[test]
    fn a_track_says_what_it_is() {
        let of = |title: &str, forced: bool, hearing_impaired: bool| {
            kind(&Stream { forced, hearing_impaired, ..track(1, "subtitle", "ass", "eng", title) })
        };
        assert_eq!(of("", false, false), "full");
        assert_eq!(of("Signs & Songs", false, false), "forced");
        assert_eq!(of("", true, false), "forced");
        assert_eq!(of("Full Subtitles", true, false), "full", "marked forced by mistake");
        assert_eq!(of("Dialogue + Signs", false, false), "full");
        assert_eq!(of("English (SDH)", false, false), "hearing_impaired");
        assert_eq!(of("", false, true), "hearing_impaired");
        assert_eq!(of("Designs of a crossing", false, false), "full", "whole words only");
        let sound = |title: &str| kind(&track(1, "audio", "aac", "eng", title));
        assert_eq!((sound("Surround"), sound("Director's Commentary")), ("main", "commentary"));
        assert_eq!(sound("Audio Description"), "described");
    }

    #[test]
    fn the_same_kind_before_the_same_language_and_never_a_conversion_when_one_can_be_drawn() {
        let all = file(vec![
            track(1, "subtitle", "ass", "eng", "Signs"),
            track(2, "subtitle", "subrip", "eng", "SDH"),
            track(3, "subtitle", "hdmv_pgs_subtitle", "en", ""),
            track(4, "subtitle", "ass", "eng", "Full, group B"),
            track(5, "subtitle", "ass", "eng", "Full, group A"),
            track(6, "subtitle", "subrip", "ger", ""),
        ]);
        let pick = |f: &MediaFacts, w: &Wanted, burn: bool| subtitles(f, &browser(), w, burn);
        assert_eq!(pick(&all, &wanted("eng", "full", "Full, group A"), true), Some((5, true)), "the title decides");
        assert_eq!(pick(&all, &wanted("en-US", "full", ""), true), Some((4, true)));
        assert_eq!(pick(&all, &wanted("eng", "forced", ""), true), Some((1, true)));
        assert_eq!(pick(&all, &wanted("deu", "hearing_impaired", ""), true), Some((6, false)));
        assert_eq!(pick(&all, &wanted("fre", "full", ""), true), None);
        assert_eq!(pick(&all, &wanted("", "full", ""), true), None, "no language is not any language");

        // Every line as pictures, or for the hard of hearing as text: the one that needs no conversion.
        let some = file(vec![all.streams[1].clone(), all.streams[2].clone(), all.streams[3].clone()]);
        assert_eq!(pick(&some, &wanted("eng", "full", ""), true), Some((2, false)));
        // Signs are no stand-in for a translation while there is one, even if it must be converted.
        let pictures = file(vec![all.streams[1].clone(), all.streams[3].clone()]);
        assert_eq!(pick(&pictures, &wanted("eng", "full", ""), true), Some((3, true)));
        assert_eq!(pick(&pictures, &wanted("eng", "full", ""), false), Some((1, false)));
        let mut app = browser();
        app.subtitles.image = vec!["pgs".into()];
        assert_eq!(subtitles(&some, &app, &wanted("eng", "full", ""), true), Some((3, true)), "it draws them itself");
    }

    #[test]
    fn the_sound_is_of_the_language_and_never_a_commentary_in_its_place() {
        let f = file(vec![
            Stream { default: true, ..track(1, "audio", "aac", "jpn", "") },
            track(2, "audio", "aac", "eng", "Commentary"),
            track(3, "audio", "aac", "eng", "Stereo"),
            track(4, "audio", "aac", "eng", "Surround"),
        ]);
        let pick = |w: &Wanted| sound(&f, &browser(), w);
        assert_eq!(pick(&wanted("en", "main", "")), Some((3, true)));
        assert_eq!(pick(&wanted("en", "main", "Surround")), Some((4, true)));
        assert_eq!(pick(&wanted("eng", "commentary", "")), Some((2, true)));
        assert_eq!(pick(&wanted("jpn", "commentary", "")), Some((1, false)));
        assert_eq!(pick(&wanted("fre", "main", "")), None);
        let only = file(vec![track(2, "audio", "aac", "eng", "Commentary")]);
        assert_eq!(sound(&only, &browser(), &wanted("eng", "main", "")), None);
    }

    /// A show with an episode for each of these files.
    fn show(files: Vec<MediaFacts>) -> Streaming {
        let db = Db::open_temp().unwrap();
        let settings = Settings::load(db.clone()).unwrap();
        settings.set("streaming.enabled", json!(true)).unwrap();
        settings.set("streaming.max_conversions", json!(4)).unwrap();
        settings.set("streaming.ffmpeg_path", json!("/nowhere/ffmpeg")).unwrap();
        let dir = db.path().parent().unwrap().to_path_buf();
        let path = dir.join("episode.mkv");
        std::fs::write(&path, "an episode").unwrap();
        let stamp = facts::file_stamp(&path).unwrap();
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO user (id, username, password_hash, role, created_at) VALUES (1, 'sam', '', 'user', 0), (2, 'alex', '', 'user', 0);
             INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
               SELECT 1, 'Shows', 'series', 'shows', id, 0 FROM quality_profile LIMIT 1;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (7, 'series', 1, 'Show', 'show', 1);",
        )
        .unwrap();
        let keyframes: Vec<u8> = [0.0f64, 4.0, 8.0].iter().flat_map(|t| t.to_le_bytes()).collect();
        for (n, facts) in files.into_iter().enumerate() {
            let id = n as i64 + 1;
            conn.execute(
                "INSERT INTO item (id, title_id, kind, season_number, episode_number, state, state_changed_at)
                 VALUES (?1, 7, 'episode', 1, ?1, 'on_disk', 0)",
                [id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES (?1, ?1, 1, ?2, 6, 1)",
                params![id, format!("{id}.mkv")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO media_facts (media_file_id, size_bytes, modified_at, read_at, facts, keyframes, keyframes_from)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, 'index')",
                params![id, stamp.0, stamp.1, serde_json::to_string(&facts).unwrap(), keyframes],
            )
            .unwrap();
        }
        drop(conn);
        Streaming::new(db, settings, dir, Arc::new(move |id| Some((path.clone(), id))))
    }

    async fn play(s: &Streaming, item_id: i64, change: impl FnOnce(&mut StartRequest)) -> Started {
        let mut request = StartRequest { item_id, remembered: true, profile: browser(), ..Default::default() };
        change(&mut request);
        s.start(1, request, 0).await.unwrap()
    }

    fn pick(subtitle: serde_json::Value) -> Change {
        Change { subtitle: Some(Some(Subtitles::read(&subtitle).unwrap())), ..Default::default() }
    }

    #[tokio::test]
    async fn a_remembered_text_subtitle_the_app_reads_itself_leaves_the_file_as_it_is() {
        let s = show(vec![file(vec![
            Stream { default: true, ..track(1, "audio", "aac", "jpn", "") },
            track(2, "subtitle", "subrip", "eng", "Full"),
        ])]);
        s.choose_tracks(1, 7, pick(json!({"language": "eng"}))).unwrap();
        let plays_mkv = |r: &mut StartRequest| r.profile.containers.push("mkv".into());
        let p = play(&s, 1, plays_mkv).await;
        assert_eq!((p.decision.method, p.decision.subtitle.unwrap().action), (plan::Method::Remux, "convert"));
        let p = play(&s, 1, |r| {
            plays_mkv(r);
            r.profile.subtitles.embedded = vec!["subrip".into()];
        })
        .await;
        let drawn = p.decision.subtitle.unwrap();
        assert_eq!((p.decision.method, drawn.action, drawn.codec.as_str()), (plan::Method::Direct, "client", "subrip"));
        assert_eq!(p.choice.unwrap().subtitle.unwrap().track, Some(2));
        // The file, and the same text by itself for who would rather load that.
        assert!(p.urls.file.is_some() && p.urls.hls.is_none() && p.urls.subtitle.unwrap().ends_with("/s/2.vtt"));
    }

    #[tokio::test]
    async fn what_was_picked_in_one_episode_holds_in_the_next_and_off_is_a_choice() {
        let first = file(vec![
            Stream { default: true, ..track(1, "audio", "aac", "jpn", "") },
            track(2, "audio", "aac", "eng", ""),
            track(3, "subtitle", "ass", "eng", "Signs"),
            track(4, "subtitle", "ass", "eng", "Full"),
        ]);
        // The same in another order, without the sound.
        let second = file(vec![
            track(1, "subtitle", "subrip", "en", "SDH"),
            Stream { default: true, ..track(2, "audio", "aac", "jpn", "") },
        ]);
        let s = show(vec![first, second]);
        // Nothing chosen: as it always was.
        let p = play(&s, 1, |_| {}).await;
        let choice = p.choice.unwrap();
        assert!(choice.subtitle.is_none() && choice.audio.is_none() && choice.message.is_none());
        assert_eq!((p.decision.audio.unwrap().index, p.decision.subtitle.is_none()), (1, true));
        assert_eq!(p.tracks.subtitles.iter().map(|t| t.kind).collect::<Vec<_>>(), ["forced", "full"]);

        let sound = read_sound(&json!({"language": "eng"})).unwrap();
        s.choose_tracks(1, 7, Change { audio: Some(Some(sound)), ..pick(json!({"language": "eng", "title": "Full"})) })
            .unwrap();
        let p = play(&s, 1, |_| {}).await;
        assert_eq!((p.decision.audio.unwrap().index, p.decision.subtitle.unwrap().index), (2, 4));
        let choice = p.choice.unwrap();
        assert_eq!((choice.subtitle.unwrap().fits, choice.message), ("exact", None));
        let p = play(&s, 2, |_| {}).await;
        assert_eq!((p.decision.audio.unwrap().index, p.decision.subtitle.unwrap().index), (2, 1));
        let choice = p.choice.unwrap();
        assert_eq!((choice.subtitle.as_ref().unwrap().fits, choice.audio.unwrap().fits), ("language", "none"));
        assert_eq!(
            choice.message.as_deref(),
            Some("This file has no English sound."),
            "those for the hard of hearing have every line too"
        );
        // Not for somebody else, and not for a start that does not ask: there nothing means none.
        let other = StartRequest { item_id: 1, remembered: true, profile: browser(), ..Default::default() };
        assert!(s.start(2, other, 0).await.unwrap().decision.subtitle.is_none());
        let p = play(&s, 1, |r| r.remembered = false).await;
        assert!(p.decision.subtitle.is_none() && p.choice.is_none());
        // What the client names comes first.
        let p = play(&s, 1, |r| r.subtitle_track = Some(3)).await;
        assert_eq!((p.decision.subtitle.unwrap().index, p.decision.audio.unwrap().index), (3, 2));

        s.choose_tracks(1, 7, pick(json!("off"))).unwrap();
        let p = play(&s, 2, |_| {}).await;
        assert!(p.decision.subtitle.is_none());
        assert_eq!(p.choice.unwrap().subtitle.unwrap().fits, "off");
        assert_eq!(s.kept_choices(1, None).unwrap()[0].audio.as_ref().unwrap().language.as_deref(), Some("eng"));

        // One made offline before that changes nothing, and a clock that is ahead does not win for ever.
        s.choose_tracks(1, 7, Change { at: Some(5), ..pick(json!({"language": "ger"})) }).unwrap();
        assert_eq!(s.kept_choices(1, None).unwrap()[0].subtitle, Some(Subtitles::Off));
        s.choose_tracks(1, 7, Change { at: Some(i64::MAX), ..pick(json!({"language": "ger"})) }).unwrap();
        s.choose_tracks(1, 7, Change { subtitle: Some(None), ..Default::default() }).unwrap();
        assert_eq!(s.kept_choices(1, None).unwrap()[0].subtitle, None);
    }

    #[tokio::test]
    async fn the_settings_hold_for_shows_never_chosen_for_and_switch_remembering_off() {
        let s = show(vec![
            file(vec![track(1, "audio", "aac", "jpn", ""), track(2, "subtitle", "subrip", "ger", "")]),
            file(vec![track(1, "audio", "aac", "jpn", ""), track(2, "subtitle", "hdmv_pgs_subtitle", "ger", "")]),
            file(vec![track(1, "audio", "aac", "jpn", "")]),
        ]);
        let set = |text: serde_json::Value| {
            let sql = "UPDATE user SET preferences = ?1 WHERE id = 1";
            s.db().write().execute(sql, [json!({"tracks": text}).to_string()]).unwrap();
        };
        set(json!({"subtitle": {"language": "deu", "kind": "full"}, "audio": {"language": "eng"}}));
        let p = play(&s, 1, |_| {}).await;
        assert_eq!(p.decision.subtitle.unwrap().index, 2);
        let choice = p.choice.unwrap();
        assert_eq!((choice.subtitle.unwrap().from, choice.audio.unwrap().fits), ("default", "none"));
        assert_eq!(choice.message, None, "a default is not told about in every film");
        // For a default nothing is converted, and that is said.
        let p = play(&s, 2, |_| {}).await;
        assert!(p.decision.subtitle.is_none() && p.decision.method == plan::Method::Remux);
        assert!(p.choice.unwrap().message.unwrap().contains("German subtitles are not shown"));
        assert_eq!(play(&s, 3, |_| {}).await.choice.unwrap().message, None);

        // The show's own choice comes first; switched off, it is kept but does not count, and no new one is kept.
        s.choose_tracks(1, 7, pick(json!("off"))).unwrap();
        assert!(play(&s, 1, |_| {}).await.decision.subtitle.is_none());
        set(json!({"remember": false, "subtitle": {"language": "ger"}}));
        assert_eq!(play(&s, 1, |_| {}).await.decision.subtitle.unwrap().index, 2);
        s.choose_tracks(1, 7, pick(json!({"language": "fre"}))).unwrap();
        set(json!({}));
        assert!(play(&s, 1, |_| {}).await.decision.subtitle.is_none(), "the old choice is there again");
    }

    #[tokio::test]
    async fn subtitles_that_cannot_be_made_now_do_not_keep_the_film_from_playing() {
        let pictures = track(2, "subtitle", "hdmv_pgs_subtitle", "eng", "");
        let s = show(vec![file(vec![track(1, "audio", "aac", "jpn", ""), pictures])]);
        s.choose_tracks(1, 7, pick(json!({"language": "eng"}))).unwrap();
        let p = play(&s, 1, |_| {}).await;
        assert_eq!(p.decision.subtitle.unwrap().action, "burn", "chosen by the person, and there is room");
        s.end_all();
        *s.inner.reserved.lock().unwrap() = 1000.0;
        let p = play(&s, 1, |_| {}).await;
        assert!(p.decision.subtitle.is_none() && p.decision.method == plan::Method::Remux);
        let choice = p.choice.unwrap();
        assert_eq!((choice.subtitle.unwrap().fits, choice.message.unwrap().contains("cannot convert")), ("none", true));
        // Who names the track gets the truth.
        let named = StartRequest { item_id: 1, subtitle_track: Some(2), profile: browser(), ..Default::default() };
        assert!(matches!(s.start(1, named, 0).await, Err(Error::Busy)));
    }
}
