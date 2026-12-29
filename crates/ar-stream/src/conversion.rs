//! Conversion profiles: what a version kept beside the original looks like, who uses them, and what
//! one does with a film. Making the versions is in `versions`.

use ar_db::DbError;
use ar_db::rusqlite::{self, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::command::AudioOp;
use crate::facts::{MediaFacts, Stream};
use crate::{Error, Result, Streaming, facts};

/// What a profile asks for. Every result is an MP4 that Apple's own player takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Take the picture over without loss where it fits (HEVC, or H.264 in 8 bits, within the two limits
    /// below). Else, and always when off, it is made anew in HEVC.
    pub copy_picture: bool,
    /// 2160, 1080 or 720, for a picture of 16 to 9: a wide film fits into the width. 0: as the original.
    pub max_height: u32,
    /// A picture with more megabits a second is not taken over. 0: no limit.
    pub max_mbps: u32,
    /// 18 looks like the original, 21 is a third smaller, 24 loses fine detail.
    pub quality: u32,
    /// Only when a sample says that the file becomes at least a quarter smaller.
    pub only_smaller: bool,
    /// Beside AAC stereo, E-AC-3 5.1 from surround sound that has to be converted.
    pub surround: bool,
    /// An E-AC-3 track with Atmos goes first.
    pub atmos_first: bool,
    /// HDR becomes SDR, for screens that show no HDR. Such a picture is never taken over.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sdr: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            copy_picture: true,
            max_height: 1080,
            max_mbps: 10,
            quality: 21,
            only_smaller: false,
            surround: true,
            atmos_first: true,
            sdr: false,
        }
    }
}

impl Settings {
    fn check(&self) -> std::result::Result<(), &'static str> {
        if ![0, 720, 1080, 2160].contains(&self.max_height) {
            return Err("The largest picture must be 720, 1080, 2160 or 0 for as it is.");
        }
        if ![18, 21, 24].contains(&self.quality) {
            return Err("The quality must be 18, 21 or 24.");
        }
        if self.max_mbps > 200 {
            return Err("The limit must be at most 200 megabits a second.");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: i64,
    pub name: String,
    pub built_in: bool,
    pub settings: Settings,
    /// Somebody looked at its first versions of existing files, and the rest may be made.
    pub go_on: bool,
    pub library_count: i64,
    pub title_count: i64,
    /// Versions it made before it was changed. They stay as they are until somebody wants them anew.
    pub older: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileInput {
    pub name: String,
    pub settings: Settings,
}

/// Which profiles a title is made with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleProfiles {
    /// The title chose for itself; else these are its library's.
    pub own: bool,
    pub profile_ids: Vec<i64>,
}

fn invalid(why: impl Into<String>) -> Error {
    Error::Invalid(why.into())
}

fn counted(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn ids(conn: &rusqlite::Connection, sql: &str, id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(sql).map_err(DbError::from)?;
    let rows = stmt.query_map([id], |r| r.get(0)).map_err(DbError::from)?;
    Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
}

impl Streaming {
    pub fn conversion_profiles(&self) -> Result<Vec<Profile>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.name, p.built_in, p.settings, p.go_on,
                        (SELECT count(*) FROM library_conversion l WHERE l.profile_id = p.id),
                        (SELECT count(*) FROM title_conversion c JOIN title t ON t.id = c.title_id
                          WHERE c.profile_id = p.id AND t.own_conversion = 1),
                        (SELECT count(*) FROM media_version v JOIN item i ON i.id = v.item_id
                           JOIN title_profile e ON e.title_id = i.title_id AND e.profile_id = p.id
                          WHERE v.profile_id = p.id AND v.state = 'ready' AND v.again = 0 AND v.settings != p.settings)
                   FROM conversion_profile p ORDER BY p.built_in DESC, p.id",
            )
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Profile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    built_in: r.get(2)?,
                    settings: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                    go_on: r.get(4)?,
                    library_count: r.get(5)?,
                    title_count: r.get(6)?,
                    older: r.get(7)?,
                })
            })
            .map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    pub fn conversion_profile(&self, id: i64) -> Result<Profile> {
        self.conversion_profiles()?.into_iter().find(|p| p.id == id).ok_or(Error::NotFound)
    }

    /// Make a profile, or change the one with `id`. Versions that were made stay as they are.
    pub fn save_conversion_profile(&self, id: Option<i64>, input: &ProfileInput) -> Result<Profile> {
        input.settings.check().map_err(invalid)?;
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(invalid("The profile name must be 1 to 64 characters."));
        }
        let before = id.map(|id| self.conversion_profile(id)).transpose()?;
        let settings = serde_json::to_string(&input.settings).unwrap_or_default();
        let conn = self.db().write();
        let taken: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM conversion_profile WHERE name = ?1 COLLATE NOCASE AND id != ?2)",
                params![name, id.unwrap_or(0)],
                |r| r.get(0),
            )
            .map_err(DbError::from)?;
        if taken {
            return Err(invalid("A profile with that name already exists."));
        }
        let saved = match before {
            Some(before) => {
                // Other settings make other files: the first ones are looked at again.
                let go_on = before.go_on && before.settings == input.settings;
                conn.execute(
                    "UPDATE conversion_profile SET name = ?1, settings = ?2, go_on = ?3 WHERE id = ?4",
                    params![name, settings, go_on, before.id],
                )
                .map_err(DbError::from)?;
                conn.execute("UPDATE media_version SET name = ?1 WHERE profile_id = ?2", params![name, before.id])
                    .map_err(DbError::from)?;
                before.id
            }
            None => {
                conn.execute(
                    "INSERT INTO conversion_profile (name, settings, created_at) VALUES (?1, ?2, ?3)",
                    params![name, settings, facts::now()],
                )
                .map_err(DbError::from)?;
                conn.last_insert_rowid()
            }
        };
        drop(conn);
        self.conversion_profile(saved)
    }

    /// Remove a profile that nobody uses. The versions it made stay.
    pub fn delete_conversion_profile(&self, id: i64) -> Result<()> {
        let profile = self.conversion_profile(id)?;
        if profile.library_count + profile.title_count > 0 {
            let mut users = Vec::new();
            if profile.library_count > 0 {
                users.push(counted(profile.library_count, "library", "libraries"));
            }
            if profile.title_count > 0 {
                users.push(counted(profile.title_count, "title", "titles"));
            }
            return Err(invalid(format!(
                "{} is used by {}. Take it off there first.",
                profile.name,
                users.join(" and ")
            )));
        }
        let conn = self.db().write();
        conn.execute("DELETE FROM media_version WHERE profile_id = ?1 AND state != 'ready'", [id])
            .map_err(DbError::from)?;
        conn.execute("DELETE FROM conversion_profile WHERE id = ?1", [id]).map_err(DbError::from)?;
        Ok(())
    }

    pub fn library_profiles(&self, library_id: i64) -> Result<Vec<i64>> {
        let sql = "SELECT profile_id FROM library_conversion WHERE library_id = ?1 ORDER BY profile_id";
        ids(&*self.db().read()?, sql, library_id)
    }

    /// The profiles of a library. New files get their versions from now on; those that are there wait
    /// for `make_existing`.
    pub fn set_library_profiles(&self, library_id: i64, profile_ids: &[i64]) -> Result<()> {
        let kind: Option<String> = self
            .db()
            .read()?
            .query_row("SELECT kind FROM library WHERE id = ?1", [library_id], |r| r.get(0))
            .optional()
            .map_err(DbError::from)?;
        if kind.ok_or(Error::NotFound)? == "music" && !profile_ids.is_empty() {
            return Err(invalid("Music is not converted."));
        }
        self.set_profiles("library_conversion", "library_id", library_id, profile_ids)?;
        self.drop_unwanted()
    }

    pub fn title_profiles(&self, title_id: i64) -> Result<TitleProfiles> {
        let conn = self.db().read()?;
        let own: Option<bool> = conn
            .query_row("SELECT own_conversion FROM title WHERE id = ?1", [title_id], |r| r.get(0))
            .optional()
            .map_err(DbError::from)?;
        let sql = "SELECT profile_id FROM title_profile WHERE title_id = ?1 ORDER BY profile_id";
        Ok(TitleProfiles { own: own.ok_or(Error::NotFound)?, profile_ids: ids(&conn, sql, title_id)? })
    }

    /// A title's own profiles (an empty list: it is not converted), or None to follow its library.
    pub fn set_title_profiles(&self, title_id: i64, profile_ids: Option<&[i64]>) -> Result<()> {
        self.title_profiles(title_id)?;
        self.set_profiles("title_conversion", "title_id", title_id, profile_ids.unwrap_or_default())?;
        self.db()
            .write()
            .execute("UPDATE title SET own_conversion = ?1 WHERE id = ?2", params![profile_ids.is_some(), title_id])
            .map_err(DbError::from)?;
        self.drop_unwanted()
    }

    fn set_profiles(&self, table: &str, column: &str, id: i64, profile_ids: &[i64]) -> Result<()> {
        let known = self.conversion_profiles()?;
        if profile_ids.iter().any(|id| !known.iter().any(|p| p.id == *id)) {
            return Err(invalid("One of the profiles does not exist any more."));
        }
        let list = serde_json::to_string(profile_ids).unwrap_or_default();
        let mut conn = self.db().write();
        let tx = conn.transaction().map_err(DbError::from)?;
        tx.execute(
            &format!("DELETE FROM {table} WHERE {column} = ?1 AND profile_id NOT IN (SELECT value FROM json_each(?2))"),
            params![id, list],
        )
        .map_err(DbError::from)?;
        // One that was there keeps the day it began.
        tx.execute(
            &format!(
                "INSERT OR IGNORE INTO {table} ({column}, profile_id, since) SELECT ?1, value, ?3 FROM json_each(?2)"
            ),
            params![id, list, facts::now()],
        )
        .map_err(DbError::from)?;
        tx.commit().map_err(DbError::from)?;
        Ok(())
    }
}

/// What a profile does with the picture of a film.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    Copy,
    /// HEVC of this height, or as high as the source.
    Encode {
        height: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    /// Left alone, and why.
    Nothing(&'static str),
    Make {
        picture: Picture,
        audio: Vec<(u32, AudioOp)>,
    },
}

/// Megabits a second of a film's picture, as near as its facts say.
pub fn picture_mbps(facts: &MediaFacts, bytes: i64) -> f64 {
    let whole = if facts.duration > 0.0 { bytes as f64 * 8.0 / facts.duration } else { 0.0 };
    let sound: u64 = facts.audio().map(|a| a.bit_rate.unwrap_or(400_000)).sum();
    let video = facts.video().and_then(|v| v.bit_rate).map(|b| b as f64);
    video.unwrap_or((whole - sound as f64).max(whole / 2.0)) / 1e6
}

/// The height a picture gets inside the largest one allowed: None when it fits as it is. A wide film is
/// held to the width: 3840x1600 becomes 1920x800, not 2592x1080.
fn height_within(video: &Stream, max_height: u32) -> Option<u32> {
    let (w, h) = (f64::from(video.width?), f64::from(video.height?));
    let (max_w, max_h) = (f64::from(max_height) * 16.0 / 9.0, f64::from(max_height));
    // Pictures of 1088 lines, or a few columns more, are the size they are called.
    if max_height == 0 || (w <= max_w * 1.02 && h <= max_h * 1.02) {
        return None;
    }
    Some(((h * (max_w / w).min(max_h / h) / 2.0).round() * 2.0) as u32)
}

/// Whether the picture could be taken over if its bitrate did not matter.
pub fn can_be_copied(facts: &MediaFacts, settings: &Settings) -> bool {
    let any = Settings { max_mbps: 0, ..settings.clone() };
    matches!(work_on(facts, &any, 0), Work::Make { picture: Picture::Copy, .. })
}

pub fn work_on(facts: &MediaFacts, settings: &Settings, bytes: i64) -> Work {
    let Some(video) = facts.video() else { return Work::Nothing("There is no picture in the file.") };
    let height = height_within(video, settings.max_height);
    let depth = video.bit_depth.unwrap_or(8);
    let plain_colour = video.pix_fmt.as_deref().is_none_or(|p| p.starts_with("yuv420p") || p.starts_with("yuvj420p"));
    let fits = height.is_none()
        && plain_colour
        && ((video.codec == "hevc" && depth <= 10) || (video.codec == "h264" && depth <= 8))
        && (settings.max_mbps == 0 || picture_mbps(facts, bytes) <= f64::from(settings.max_mbps));
    let becomes_sdr = settings.sdr && video.hdr.is_some();
    let picture =
        if settings.copy_picture && fits && !becomes_sdr { Picture::Copy } else { Picture::Encode { height } };
    let native = |a: &Stream| matches!(a.codec.as_str(), "aac" | "eac3");
    if picture == Picture::Copy
        && crate::plan::container_name(facts) == "mp4"
        && facts.audio().all(native)
        && facts.subtitles().all(|s| s.codec == "mov_text")
    {
        return Work::Nothing("The original plays on every device as it is.");
    }
    let mut tracks: Vec<&Stream> = facts.audio().collect();
    if settings.atmos_first {
        tracks.sort_by_key(|a| !(a.atmos && a.codec == "eac3"));
    } else {
        tracks.sort_by_key(|a| !a.default);
    }
    let mut audio = Vec::new();
    for a in &tracks {
        if native(a) {
            audio.push((a.index, AudioOp::Copy));
            continue;
        }
        let surround = a.channels.unwrap_or(2) > 2;
        // Its own E-AC-3 track says the same as one made from the lossless track beside it.
        let has_surround = facts.audio().any(|b| {
            b.codec == "eac3" && b.channels.unwrap_or(2) > 2 && b.language == a.language && b.title == a.title
        });
        if surround && settings.surround && !has_surround {
            audio.push((a.index, AudioOp::Encode { codec: "eac3".into(), channels: 6, bitrate: 640 }));
        }
        let channels = a.channels.unwrap_or(2).clamp(1, 2);
        audio.push((a.index, AudioOp::Encode { codec: "aac".into(), channels, bitrate: 96 * channels }));
    }
    Work::Make { picture, audio }
}

/// Bits a second of the sound tracks a version gets.
pub fn sound_bits(facts: &MediaFacts, audio: &[(u32, AudioOp)]) -> u64 {
    audio
        .iter()
        .map(|(index, op)| match op {
            AudioOp::Encode { bitrate, .. } => u64::from(*bitrate) * 1000,
            AudioOp::Copy => facts.audio().find(|a| a.index == *index).and_then(|a| a.bit_rate).unwrap_or(400_000),
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(codec: &str, depth: u32, size: (u32, u32), sound: &[(&str, u32)]) -> MediaFacts {
        let mut streams = vec![Stream {
            kind: "video".into(),
            codec: codec.into(),
            bit_depth: Some(depth),
            width: Some(size.0),
            height: Some(size.1),
            ..Default::default()
        }];
        for (n, (codec, channels)) in sound.iter().enumerate() {
            streams.push(Stream {
                index: n as u32 + 1,
                kind: "audio".into(),
                codec: (*codec).into(),
                channels: Some(*channels),
                ..Default::default()
            });
        }
        MediaFacts { container: "matroska,webm".into(), duration: 1000.0, streams, ..Default::default() }
    }

    /// Bytes of a film of 1000 seconds.
    fn at(mbps: i64) -> i64 {
        mbps * 125_000_000
    }

    fn picture(facts: &MediaFacts, settings: &Settings, mbps: i64) -> Option<Picture> {
        match work_on(facts, settings, at(mbps)) {
            Work::Make { picture, .. } => Some(picture),
            Work::Nothing(_) => None,
        }
    }

    #[test]
    fn a_device_file_takes_the_picture_over_when_it_is_native_and_small_enough() {
        let devices = Settings::default();
        let anew = Some(Picture::Encode { height: None });
        let aac = [("aac", 2)];
        for (codec, depth, mbps, wanted) in [
            ("hevc", 10, 4, Some(Picture::Copy)),
            ("h264", 8, 8, Some(Picture::Copy)),
            ("h264", 10, 4, anew),
            ("av1", 10, 2, anew),
            ("hevc", 8, 20, anew),
        ] {
            assert_eq!(
                picture(&film(codec, depth, (1920, 1080), &aac), &devices, mbps),
                wanted,
                "{codec} {depth} {mbps}"
            );
        }
        let mut native = film("hevc", 10, (1920, 1080), &aac);
        native.container = "mov,mp4,m4a,3gp,3g2,mj2".into();
        assert_eq!(picture(&native, &devices, 4), None);
        native.streams[1].codec = "dts".into();
        assert_eq!(picture(&native, &devices, 4), Some(Picture::Copy));
        // The other profile always encodes.
        let smaller = Settings { copy_picture: false, ..devices };
        assert_eq!(picture(&film("hevc", 10, (1920, 1080), &aac), &smaller, 4), anew);
    }

    #[test]
    fn a_wide_film_is_held_to_the_width() {
        for (size, height) in [
            ((3840, 2160), Some(1080)),
            ((3840, 1600), Some(800)),
            ((3836, 1604), Some(802)),
            ((2880, 2160), Some(1080)),
            ((1920, 1088), None),
            ((1920, 800), None),
            ((1280, 720), None),
        ] {
            let facts = film("hevc", 10, size, &[]);
            assert_eq!(picture(&facts, &Settings::default(), 20), Some(Picture::Encode { height }), "{size:?}");
        }
    }

    #[test]
    fn sound_becomes_what_every_device_plays_and_atmos_goes_first() {
        let mut facts =
            film("hevc", 10, (1920, 1080), &[("truehd", 8), ("eac3", 6), ("flac", 2), ("dts", 6), ("opus", 1)]);
        facts.streams[1].language = Some("eng".into());
        (facts.streams[2].language, facts.streams[2].atmos) = (Some("eng".into()), true);
        facts.streams[4].language = Some("deu".into());
        let sound = |settings: &Settings| match work_on(&facts, settings, at(4)) {
            Work::Make { audio, .. } => audio
                .into_iter()
                .map(|(i, op)| match op {
                    AudioOp::Copy => format!("{i} copy"),
                    AudioOp::Encode { codec, channels, .. } => format!("{i} {codec} {channels}"),
                })
                .collect::<Vec<_>>(),
            Work::Nothing(why) => vec![why.into()],
        };
        // The lossless track beside the E-AC-3 one of the same language gives only a stereo track.
        assert_eq!(sound(&Settings::default()), ["2 copy", "1 aac 2", "3 aac 2", "4 eac3 6", "4 aac 2", "5 aac 1"]);
        let plain = Settings { surround: false, atmos_first: false, ..Default::default() };
        assert_eq!(sound(&plain), ["1 aac 2", "2 copy", "3 aac 2", "4 aac 2", "5 aac 1"]);
    }
}
