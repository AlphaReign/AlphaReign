//! Kept versions with the real ffmpeg, on short invented films: what is in them, what a device gets,
//! what is made first, and what happens when somebody watches, the server stops or the disk is full.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ar_db::{Db, Settings};
use ar_stream::command::SubtitleFormat;
use ar_stream::conversion::{ProfileInput, Settings as Wanted};
use ar_stream::estimate::Files;
use ar_stream::plan::{Method, Profile};
use ar_stream::plays::Viewer;
use ar_stream::versions::{FOLDER, SIDE};
use ar_stream::{Previous, StartRequest, Started, Streaming, facts};

#[cfg(unix)]
mod killed;

const DEVICES: i64 = 1;
const SMALLER: i64 = 2;

fn have_tools() -> bool {
    let have = |tool: &str| Command::new(tool).arg("-version").output().is_ok_and(|o| o.status.success());
    let both = have("ffmpeg") && have("ffprobe");
    if !both {
        eprintln!("ffmpeg is not installed; skipped");
    }
    both
}

fn ffmpeg(args: &[&str], out: &Path) {
    let run = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(out).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

/// A server with one library of films in a folder of its own.
struct Server {
    db: Db,
    settings: Settings,
    root: PathBuf,
    streaming: Streaming,
}

impl Server {
    fn new() -> Server {
        let db = Db::open_temp().unwrap();
        let settings = Settings::load(db.clone()).unwrap();
        settings.set("streaming.enabled", serde_json::json!(true)).unwrap();
        settings.set("streaming.hardware", serde_json::json!("none")).unwrap();
        settings.set("streaming.max_conversions", serde_json::json!(4)).unwrap();
        settings.set("storage.min_free_gb", serde_json::json!(0)).unwrap();
        let root = db.path().parent().unwrap().join("library");
        std::fs::create_dir_all(&root).unwrap();
        db.write()
            .execute_batch(
                "INSERT INTO user (id, username, password_hash, role, created_at) VALUES (1, 'sam', '', 'user', 0);
                 INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 1, 'Films', 'movie', 'films', id, 0 FROM quality_profile LIMIT 1;",
            )
            .unwrap();
        let streaming = open(&db, &settings, &root);
        Server { db, settings, root, streaming }
    }

    /// The program ends and starts again.
    fn restart(&mut self) {
        self.streaming = open(&self.db, &self.settings, &self.root);
        self.streaming.recover_versions().unwrap();
    }

    /// Film `id`, whose file has this name and came to the library at `added`.
    fn add(&self, id: i64, name: &str, added: i64) {
        let size = std::fs::metadata(self.root.join(name)).unwrap().len();
        self.db
            .write()
            .execute_batch(&format!(
                "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES ({id}, 'movie', 1, 'Film {id}', 'film {id}', 1);
                 INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES ({id}, {id}, 'movie', 'on_disk', 0);
                 INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at)
                   VALUES ({id}, {id}, 1, '{name}', {size}, {added});",
            ))
            .unwrap();
    }

    fn number(&self, sql: &str) -> i64 {
        self.db.read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn text(&self, sql: &str) -> String {
        self.db.read().unwrap().query_row(sql, [], |r| r.get::<_, Option<String>>(0)).unwrap().unwrap_or_default()
    }

    /// From now on ffmpeg gets `more` before the argument `before` in runs that look like `which`.
    fn change_ffmpeg(&self, which: &str, before: &str, more: &str) {
        let dir = self.db.path().parent().unwrap();
        let changed = format!(
            "#!/bin/sh\ncase \"$*\" in {which})
  for a do shift; if [ \"$a\" = {before} ]; then set -- \"$@\" {more}; fi; set -- \"$@\" \"$a\"; done;;
esac\nexec ffmpeg \"$@\"\n"
        );
        for (name, text) in [("changed-ffmpeg", changed.as_str()), ("ffprobe", "#!/bin/sh\nexec ffprobe \"$@\"\n")] {
            std::fs::write(dir.join(name), text).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let path = dir.join("changed-ffmpeg").to_string_lossy().into_owned();
        self.settings.set("streaming.ffmpeg_path", serde_json::json!(path)).unwrap();
    }

    async fn make_all(&self) {
        while self.streaming.make_next_version().await.unwrap() {}
    }

    async fn play(&self, item: i64, change: impl FnOnce(&mut StartRequest)) -> Started {
        let mut request = StartRequest { item_id: item, profile: new_device(), ..Default::default() };
        change(&mut request);
        self.streaming.start(1, request, 0).await.unwrap()
    }
}

fn open(db: &Db, settings: &Settings, root: &Path) -> Streaming {
    let (files, folder, library) = (db.clone(), root.to_path_buf(), root.to_path_buf());
    let resolve = move |id: i64| {
        let conn = files.read().ok()?;
        conn.query_row("SELECT path, item_id FROM media_file WHERE id = ?1", [id], |r| {
            Ok((folder.join(r.get::<_, String>(0)?), r.get(1)?))
        })
        .ok()
    };
    let data = db.path().parent().unwrap().to_path_buf();
    let streaming = Streaming::new(db.clone(), settings.clone(), data, Arc::new(resolve));
    streaming.set_library_root(Arc::new(move |id| (id == 1).then(|| library.clone())));
    streaming
}

/// A device like a new phone, whose player draws styled subtitles and pictures itself.
fn new_device() -> ar_stream::plan::Profile {
    serde_json::from_value(serde_json::json!({
        "containers": ["mp4"],
        "video": [{"codec": "h264"}, {"codec": "hevc", "bitDepth": [8, 10], "hdr": ["hdr10", "hlg", "dovi"]}],
        "audio": [{"codec": "aac"}, {"codec": "eac3", "maxChannels": 6, "atmos": true}],
        "subtitles": {"text": ["webvtt"], "styled": ["ass"], "image": ["pgs"]}
    }))
    .unwrap()
}

const STYLED: &str = "[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Invented Sans,24,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,2,10,10,10,1
Style: Sign,Invented Sans,18,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,8,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,Where is the {\\i1}lantern{\\i0}?
Dialogue: 0,0:00:05.00,0:00:07.00,Sign,,0,0,0,,{\\pos(320,40)}Harbour
Dialogue: 0,0:00:08.00,0:00:10.00,Default,,0,0,0,,On the boat.
";

/// One small white picture, shown from second 2 to second 4, as a Blu-ray stores it.
fn pictures() -> Vec<u8> {
    let mut out = Vec::new();
    let mut part = |at: u32, kind: u8, body: &[u8]| {
        out.extend(b"PG");
        out.extend((at * 90_000).to_be_bytes());
        out.extend([0; 4]);
        out.push(kind);
        out.extend((body.len() as u16).to_be_bytes());
        out.extend(body);
    };
    let window = [1, 0, 0, 10, 0, 10, 0, 16, 0, 8];
    let size = [2, 128, 1, 104, 16]; // 640x360
    let shown = [&size[..], &[0, 1, 0x80, 0, 0, 1, 0, 0, 0, 0, 0, 10, 0, 10]].concat();
    part(2, 0x16, &shown);
    part(2, 0x17, &window);
    part(2, 0x14, &[0, 0, 1, 235, 128, 128, 255]);
    // 8 lines of 16 pixels of colour 1.
    let lines: Vec<u8> = [0u8, 0x90, 1, 0, 0].repeat(8);
    let length = (lines.len() as u32 + 4).to_be_bytes();
    part(2, 0x15, &[&[0, 0, 0, 0xC0, length[1], length[2], length[3], 0, 16, 0, 8], &lines[..]].concat());
    part(2, 0x80, &[]);
    part(4, 0x16, &[&size[..], &[0, 2, 0, 0, 0, 0]].concat());
    part(4, 0x17, &window);
    part(4, 0x80, &[]);
    out
}

/// Twelve seconds shaped like an anime release: 10-bit H.264, lossless surround and a second language,
/// styled subtitles with a sign and a font, picture subtitles and plain ones.
fn anime(root: &Path, name: &str) -> PathBuf {
    let work = root.parent().unwrap();
    let (ass, sup, srt, font) = (work.join("a.ass"), work.join("a.sup"), work.join("a.srt"), work.join("Invented.ttf"));
    std::fs::write(&ass, STYLED.replace("\\\\", "\\")).unwrap();
    std::fs::write(&sup, pictures()).unwrap();
    std::fs::write(&srt, "1\n00:00:01,000 --> 00:00:03,000\nWo ist die Laterne?\n\n").unwrap();
    std::fs::write(&font, "an invented font").unwrap();
    let film = root.join(name);
    let path = |p: &Path| p.to_string_lossy().into_owned();
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=12"][..],
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=300:duration=12",
                "-i",
                &path(&ass),
                "-i",
                &path(&sup),
                "-i",
                &path(&srt),
            ],
            &["-map", "0", "-map", "1", "-map", "1", "-map", "2", "-map", "3", "-map", "4"],
            // As large as real ones are beside their version, so that this one is no larger than its original.
            &[
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "10",
                "-pix_fmt",
                "yuv420p10le",
                "-g",
                "48",
                "-bf",
                "0",
            ],
            &[
                "-c:a:0", "flac", "-ac:a:0", "6", "-c:a:1", "aac", "-ac:a:1", "2", "-c:s:0", "ass", "-c:s:1", "copy",
                "-c:s:2", "srt",
            ],
            &["-metadata:s:a:0", "language=jpn", "-metadata:s:a:0", "title=Japanese"],
            &["-metadata:s:a:1", "language=eng", "-metadata:s:a:1", "title=English", "-metadata:s:s:0", "language=eng"],
            &["-metadata:s:s:0", "title=Full", "-metadata:s:s:1", "language=eng", "-metadata:s:s:2", "language=ger"],
            &["-attach", &path(&font), "-metadata:s:t:0", "mimetype=font/ttf"],
        ]
        .concat(),
        &film,
    );
    film
}

/// A few seconds of H.264 with a sound the devices do not take.
fn simple(root: &Path, name: &str, seconds: u32) -> PathBuf {
    let film = root.join(name);
    let picture = format!("testsrc2=size=320x180:rate=24:duration={seconds}");
    let sound = format!("sine=frequency=500:duration={seconds}");
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &sound, "-c:v", "libx264", "-preset", "ultrafast"][..],
            &["-pix_fmt", "yuv420p", "-g", "24", "-c:a", "ac3", "-metadata:s:a:0", "language=eng"],
        ]
        .concat(),
        &film,
    );
    film
}

/// What the picture of a file is, decoded.
fn picture(film: &Path) -> String {
    let args = ["-map", "0:v:0", "-fps_mode", "passthrough", "-f", "md5", "-"];
    let run = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(film).args(args).output().unwrap();
    String::from_utf8_lossy(&run.stdout).into_owned()
}

fn made_in(root: &Path, file: i64, profile: i64) -> PathBuf {
    root.join(FOLDER).join(format!("{file}-{profile}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anime_episode_becomes_a_file_every_device_plays_and_nothing_of_it_is_lost() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let film = anime(&server.root, "episode.mkv");
    let before = (std::fs::read(&film).unwrap(), std::fs::metadata(&film).unwrap().modified().unwrap());
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    server.add(1, "episode.mkv", i64::MAX / 2);
    server.streaming.look_at_versions().unwrap();
    server.make_all().await;
    assert_eq!(server.text("SELECT state FROM media_version"), "ready");

    let folder = made_in(&server.root, 1, DEVICES);
    let made = facts::probe(Path::new("ffprobe"), &folder.join("film.mp4")).await.unwrap();
    let video = made.video().unwrap();
    assert_eq!((video.codec.as_str(), video.bit_depth), ("hevc", Some(10)));
    let sound: Vec<_> = made.audio().map(|a| (a.codec.as_str(), a.channels, a.language.as_deref())).collect();
    let (japanese, english) = (Some("jpn"), Some("eng"));
    assert_eq!(sound, [("eac3", Some(6), japanese), ("aac", Some(2), japanese), ("aac", Some(2), english)]);
    // The styled one stands before the plain one in the original, and behind it here: only the plain one is
    // named after the original's track.
    let told: facts::MediaFacts = serde_json::from_str(&server.text("SELECT facts FROM media_version")).unwrap();
    let plain: Vec<_> = told.subtitles().filter(|s| s.codec == "mov_text").map(|s| s.source_index).collect();
    assert_eq!(plain, [Some(5)]);
    let first = made.subtitles().next().unwrap();
    assert!(told.subtitles().any(|s| s.index == first.index && s.language.as_deref() == Some("ger")));
    let texts: Vec<_> = made.subtitles().map(|s| (s.codec.as_str(), s.language.as_deref())).collect();
    assert_eq!(texts, [("mov_text", Some("ger")), ("mov_text", Some("eng"))]);
    assert_eq!(
        std::fs::read(folder.join("fonts").read_dir().unwrap().next().unwrap().unwrap().path()).unwrap(),
        b"an invented font"
    );
    let names: Vec<_> =
        std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(names.len(), 4, "the film, two subtitles and the fonts: {names:?}");
    assert_eq!((std::fs::read(&film).unwrap(), std::fs::metadata(&film).unwrap().modified().unwrap()), before);

    // A new device gets it as it is, with the styled lines, the pictures and the font beside it.
    let play = server.play(1, |_| {}).await;
    assert_eq!((play.decision.method, play.version_id > 0, play.versions.len()), (Method::Direct, true, 2));
    let subtitles: Vec<_> = play.tracks.subtitles.iter().map(|s| (s.codec.as_str(), s.index >= SIDE)).collect();
    assert_eq!(subtitles, [("mov_text", false), ("ass", true), ("hdmv_pgs_subtitle", true)]);
    assert_eq!(play.tracks.audio[0].title.as_deref(), Some("Japanese"));
    let styled = &play.tracks.subtitles[1];
    assert_eq!(styled.title.as_deref(), Some("Full"));
    let session = server.streaming.by_id(&play.session_id).unwrap();
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
    let lines = read(server.streaming.subtitle(&session, styled.index, SubtitleFormat::Ass, false).await.unwrap());
    assert!(lines.contains("Invented Sans") && lines.contains("\\pos(320,40)"), "{lines}");
    let plain = read(server.streaming.subtitle(&session, styled.index, SubtitleFormat::WebVtt, false).await.unwrap());
    assert!(plain.contains("Where is the"), "{plain}");
    let pictures = play.tracks.subtitles[2].index;
    let pictures = server.streaming.subtitle(&session, pictures, SubtitleFormat::Sup, false).await.unwrap();
    assert!(std::fs::read(pictures).unwrap().starts_with(b"PG"));
    let font = play.urls.fonts[0].rsplit('/').next().unwrap();
    assert_eq!(std::fs::read(server.streaming.font(&session, font).await.unwrap()).unwrap(), b"an invented font");

    // Tracks chosen in the numbers of what plays stay the same tracks in the original, and back.
    let english = play.tracks.audio[2].index;
    let original = server
        .play(1, |r| {
            (r.version_id, r.audio_track, r.subtitle_track) = (Some(0), Some(english), Some(styled.index));
        })
        .await;
    let track = |s: &Started| {
        let of =
            |tracks: &[ar_stream::Track], index: u32| tracks.iter().find(|t| t.index == index).unwrap().title.clone();
        let audio = of(&s.tracks.audio, s.decision.audio.as_ref().unwrap().index);
        (audio.unwrap(), of(&s.tracks.subtitles, s.decision.subtitle.as_ref().unwrap().index).unwrap())
    };
    assert_eq!((original.version_id, track(&original)), (0, ("English".into(), "Full".into())));
    let numbers =
        |s: &Started| (s.decision.audio.as_ref().map(|a| a.index), s.decision.subtitle.as_ref().map(|a| a.index));
    let (audio, subtitle) = numbers(&original);
    let again = server.play(1, |r| (r.audio_track, r.subtitle_track) = (audio, subtitle)).await;
    assert_eq!((again.version_id > 0, track(&again)), (true, ("English".into(), "Full".into())));

    // A device that cannot draw the pictures gets them drawn into the original's picture.
    let burnt = server
        .play(1, |r| {
            r.profile.subtitles.image.clear();
            r.subtitle_track = Some(play.tracks.subtitles[2].index);
        })
        .await;
    assert_eq!(burnt.version_id, 0);
    assert_eq!(burnt.decision.subtitle.as_ref().unwrap().action, "burn");

    // A version that does not play is not sent to this device again, unless somebody chooses it.
    let previous = Previous { session_id: again.session_id.clone(), failed: "decode".into(), detail: None };
    let next = server.play(1, |r| r.previous = Some(previous)).await;
    assert_eq!((next.version_id, next.versions.len()), (0, 2));
    assert_eq!(server.play(1, |_| {}).await.version_id, 0);
    let version = again.version_id;
    assert_eq!(server.play(1, |r| r.version_id = Some(version)).await.version_id, version);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_that_fits_is_taken_over_without_loss() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let film = simple(&server.root, "film.mkv", 6);
    server.add(1, "film.mkv", 1);
    server.streaming.set_title_profiles(1, Some(&[DEVICES])).unwrap();
    assert_eq!(server.streaming.make_existing(Files::Title(1), DEVICES).unwrap(), 1);
    server.make_all().await;
    let made = made_in(&server.root, 1, DEVICES).join("film.mp4");
    assert_eq!(server.text("SELECT state || copied FROM media_version"), "ready1");
    assert_eq!(picture(&made), picture(&film));
    assert_eq!(server.play(1, |_| {}).await.decision.method, Method::Direct);
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_files_wait_for_a_look_at_the_first_five_and_new_ones_do_not() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let streaming = &server.streaming;
    simple(&server.root, "1.mkv", 2);
    for id in 1..=7 {
        if id > 1 {
            std::fs::copy(server.root.join("1.mkv"), server.root.join(format!("{id}.mkv"))).unwrap();
        }
        server.add(id, &format!("{id}.mkv"), 1);
        streaming.read_facts(id, false).await.unwrap();
    }
    streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    streaming.look_at_versions().unwrap();
    assert_eq!(server.number("SELECT count(*) FROM media_version"), 0, "nothing without being asked");
    let estimate = streaming.estimate_existing(Files::Library(1), DEVICES).await.unwrap();
    assert_eq!((estimate.files, estimate.make, estimate.unread), (7, 7, 0));
    assert!(estimate.bytes > 0 && estimate.seconds > 0 && estimate.free_bytes.is_some());

    assert_eq!(streaming.make_existing(Files::Library(1), DEVICES).unwrap(), 7);
    server.make_all().await;
    let ready = || server.number("SELECT count(*) FROM media_version WHERE state = 'ready'");
    assert_eq!(ready(), 5);
    assert_eq!(streaming.profiles_to_look_at().unwrap()[0].2, 2);
    // A new film does not wait for that.
    std::fs::copy(server.root.join("1.mkv"), server.root.join("8.mkv")).unwrap();
    server.add(8, "8.mkv", i64::MAX / 2);
    streaming.look_at_versions().unwrap();
    server.make_all().await;
    assert_eq!((ready(), server.text("SELECT state FROM media_version WHERE media_file_id = 8")), (6, "ready".into()));
    streaming.versions_go_on(DEVICES).unwrap();
    server.make_all().await;
    assert_eq!(ready(), 8);

    // One removed by hand is not made again by itself; its original is there.
    let id = server.number("SELECT id FROM media_version WHERE media_file_id = 8");
    streaming.remove_version(id).unwrap();
    streaming.look_at_versions().unwrap();
    server.make_all().await;
    assert!(!made_in(&server.root, 8, DEVICES).exists() && server.root.join("8.mkv").exists());

    // The versions of a film that is gone go at once, also when it comes back one day: it is a new file then.
    // One that is kept and may be put back keeps them for a day. One that was replaced gets a new one.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let set = |sql: &str| server.db.write().execute_batch(sql).unwrap();
    set(&format!(
        "UPDATE media_file SET deleted_at = {0}, kept_path = 'kept/1.mkv' WHERE id = 1;
         UPDATE media_file SET deleted_at = {1}, kept_path = 'kept/2.mkv' WHERE id = 2;
         UPDATE media_file SET deleted_at = {0} WHERE id IN (4, 5)",
        now - 100,
        now - 90_000
    ));
    simple(&server.root, "3.mkv", 4);
    set(&format!(
        "UPDATE media_file SET size_bytes = {} WHERE id = 3",
        std::fs::metadata(server.root.join("3.mkv")).unwrap().len()
    ));
    assert_eq!(server.play(3, |_| {}).await.version_id, 0, "not the version of another film");
    streaming.end_all();
    let there = |id: i64| made_in(&server.root, id, DEVICES).exists();
    assert_eq!(streaming.drop_versions_of_deleted().unwrap(), 3);
    assert_eq!([1, 2, 4, 5, 6].map(there), [true, false, false, false, true]);
    // Not while somebody still watches it.
    let watches = server.play(6, |_| {}).await;
    assert!(watches.version_id > 0);
    set("UPDATE media_file SET deleted_at = 1 WHERE id = 6");
    assert_eq!((streaming.drop_versions_of_deleted().unwrap(), there(6)), (0, true));
    streaming.end_all();
    streaming.look_at_versions().unwrap();
    assert_eq!((there(1), there(3), there(6)), (true, false, false));
    server.make_all().await;
    assert!(there(3) && server.play(3, |_| {}).await.version_id > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stands_still_while_somebody_watches_and_survives_a_stop_at_any_time() {
    if !have_tools() {
        return;
    }
    let mut server = Server::new();
    anime(&server.root, "1.mkv");
    simple(&server.root, "2.mkv", 6);
    for id in [1, 2] {
        server.add(id, &format!("{id}.mkv"), 1);
    }
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    // Slow enough to look at it: the encoder gets the film at twice the speed of watching.
    server.change_ffmpeg("*film.mp4*", "-i", "-readrate 2");
    server.streaming.make_existing(Files::Title(1), DEVICES).unwrap();
    let until = async |streaming: &Streaming, step: &str| {
        let since = Instant::now();
        while streaming.making().is_none_or(|m| m.step != step || m.progress <= 0.0) {
            assert!(since.elapsed() < Duration::from_secs(120), "never at {step}: {:?}", streaming.making());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    // Stopped in the middle of the work, and (the second time) of the look at what was made.
    for step in ["convert", "check"] {
        let making = tokio::spawn({
            let streaming = server.streaming.clone();
            async move { streaming.make_next_version().await }
        });
        until(&server.streaming, step).await;
        if step == "convert" {
            let play = server.play(2, |_| {}).await;
            assert_eq!(server.streaming.versions_wait_for(), Some("playback"));
            // However busy the computer is: it comes to a stand, and goes on.
            let now = || server.streaming.making().map(|m| (m.step != step, m.progress));
            let since = Instant::now();
            let before = loop {
                let before = now().expect("it is still being made");
                tokio::time::sleep(Duration::from_millis(1500)).await;
                if now() == Some(before) {
                    break before;
                }
                assert!(since.elapsed() < Duration::from_secs(60), "it goes on beside somebody who watches");
            };
            server.streaming.end(&play.session_id);
            let since = Instant::now();
            while now() == Some(before) {
                assert!(since.elapsed() < Duration::from_secs(60), "it does not go on after {before:?}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(now().is_some_and(|after| after > before), "{:?} after {before:?}", now());
        }
        making.abort();
        let _ = making.await;
        assert_eq!(server.text("SELECT state FROM media_version"), "making");
        assert!(server.root.join(FOLDER).join(".making-1").exists());
        server.restart();
        assert_eq!(server.text("SELECT state FROM media_version"), "waiting");
        // What is done stays: see a_version_is_made_in_pieces_and_a_stop_costs_only_one.
        assert!(server.root.join(FOLDER).join(".making-1").exists());
        assert_eq!(server.play(1, |_| {}).await.version_id, 0);
        server.streaming.end_all();
    }
    // Held by the owner, and then without room on the disk.
    server.settings.set("streaming.versions_paused", serde_json::json!(true)).unwrap();
    assert!(!server.streaming.make_next_version().await.unwrap());
    server.settings.set("streaming.versions_paused", serde_json::json!(false)).unwrap();
    server.settings.set("storage.min_free_gb", serde_json::json!(100_000)).unwrap();
    assert!(!server.streaming.make_next_version().await.unwrap() && server.streaming.versions_need_room());
    assert_eq!(server.text("SELECT state FROM media_version"), "waiting");
    server.settings.set("storage.min_free_gb", serde_json::json!(0)).unwrap();
    server.make_all().await;
    assert_eq!(server.text("SELECT state FROM media_version"), "ready");
    assert!(!server.streaming.versions_need_room());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_film_that_would_hardly_become_smaller_is_left_alone_with_the_reason() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let picture = ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=12"];
    let small = ["-c:v", "libx264", "-preset", "slow", "-crf", "34", "-pix_fmt", "yuv420p"];
    ffmpeg(&[&picture[..], &small].concat(), &server.root.join("small.mkv"));
    let large = ["-c:v", "libx264", "-preset", "ultrafast", "-crf", "4", "-pix_fmt", "yuv420p"];
    ffmpeg(&[&picture[..], &large].concat(), &server.root.join("large.mkv"));
    for (id, name) in [(1, "small.mkv"), (2, "large.mkv")] {
        server.add(id, name, 1);
    }
    server.streaming.set_library_profiles(1, &[SMALLER]).unwrap();
    server.streaming.make_existing(Files::Library(1), SMALLER).unwrap();
    // One title chooses to have none: it does not wait any more.
    server.streaming.set_title_profiles(2, Some(&[])).unwrap();
    assert_eq!(server.number("SELECT count(*) FROM media_version"), 1);
    server.streaming.set_title_profiles(2, None).unwrap();
    server.streaming.make_existing(Files::Library(1), SMALLER).unwrap();
    server.make_all().await;
    let of = |id: i64| {
        server.text(&format!(
            "SELECT state || ': ' || coalesce(reason, '') FROM media_version WHERE media_file_id = {id}"
        ))
    };
    assert!(of(1).starts_with("left: It would become"), "{}", of(1));
    assert_eq!(of(2), "ready: ");
    let sizes = server.number("SELECT 100 * size_bytes / source_bytes FROM media_version WHERE media_file_id = 2");
    assert!(sizes < 75, "{sizes} percent");
    assert_eq!(std::fs::read_dir(server.root.join(FOLDER)).unwrap().count(), 1 + 3, "nothing half-made stays");
    // Other media servers that read the same library find no film twice.
    for file in [".ignore", ".embyignore", ".plexignore"] {
        assert!(server.root.join(FOLDER).join(file).exists() && !server.root.join(file).exists(), "{file}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_version_does_not_become_larger_than_its_original() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    // Grain, stored in different sizes: 10-bit H.264 has to be converted, 8-bit only for its bitrate.
    let picture = ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=12,noise=alls=14:allf=t"];
    for (id, name, depth, bits) in [
        (1, "large.mkv", "yuv420p10le", "20M"),
        (2, "middle.mkv", "yuv420p10le", "3500k"),
        (3, "tight.mkv", "yuv420p10le", "150k"),
        (4, "kept.mkv", "yuv420p", "1300k"),
    ] {
        let how = ["-c:v", "libx264", "-preset", "medium", "-b:v", bits, "-maxrate", bits, "-bufsize", bits];
        ffmpeg(&[&picture[..], &how, &["-pix_fmt", depth, "-g", "48"]].concat(), &server.root.join(name));
        server.add(id, name, 1);
    }
    let settings = Wanted { max_mbps: 1, ..Default::default() };
    let input = ProfileInput { name: "Test".into(), settings };
    let profile = server.streaming.save_conversion_profile(None, &input).unwrap().id;
    server.streaming.set_library_profiles(1, &[profile]).unwrap();
    for id in 1..=3 {
        server.streaming.make_existing(Files::Title(id), profile).unwrap();
    }
    server.make_all().await;
    // A film that no quality makes smaller, as far as the samples say.
    server.change_ffmpeg("*sample.mp4*", "-y", "-crf 2 -q:v 98");
    server.streaming.make_existing(Files::Title(4), profile).unwrap();
    server.make_all().await;
    let of = |id: i64| {
        let row = format!("FROM media_version WHERE media_file_id = {id}");
        let part = server.number(&format!("SELECT 100 * coalesce(size_bytes, 0) / source_bytes {row}"));
        let copied = server.number(&format!("SELECT copied {row}")) == 1;
        (server.text(&format!("SELECT state || ': ' || coalesce(reason, '') {row}")), part, copied)
    };
    let all = [of(1), of(2), of(3), of(4)];
    assert!(all[0].0 == "ready: " && all[0].1 < 100, "{all:?}");
    assert!(all[1].0.starts_with("ready: Made with quality 2") && all[1].1 <= 110, "{all:?}");
    assert!(all[2].0.starts_with("ready: It is larger than the original") && !all[2].2, "{all:?}");
    assert!(all[3].0 == "ready: " && all[3].1 <= 101 && all[3].2, "{all:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_version_with_another_picture_than_its_original_is_not_used_and_says_why() {
    if !have_tools() || cfg!(windows) {
        return;
    }
    let server = Server::new();
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    // Converted, as its picture is 10-bit H.264; and one that is taken over, whose picture is compared too.
    anime(&server.root, "1.mkv");
    server.add(1, "1.mkv", 1);
    let reason = || server.text("SELECT state || ': ' || coalesce(reason, '') FROM media_version");
    let film = "*film.mp4*";
    for (which, before, more, why) in [
        (film, "-y", "-vf lutyuv=u=60:v=60,format=yuv420p10le", "Its picture is green"),
        (film, "-y", "-vf lutyuv=y=64:u=512:v=512", "Its picture is black"),
        (film, "-y", "-vf crop=632:360:8:0,pad=640:360:0:0", "Its picture is shifted"),
        (film, "-y", "-vf trim=start=3,setpts=PTS-STARTPTS,tpad=stop=-1:stop_mode=clone -t 12", "Its picture is"),
        (film, "-y", "-vf scale=64:36,scale=640:360", "Its picture is"),
        ("*sample.mp4*", "-y", "-vf lutyuv=u=60:v=60,format=yuv420p10le", "The picture of a sample is green"),
    ] {
        server.change_ffmpeg(which, before, more);
        server.streaming.make_existing(Files::Library(1), DEVICES).unwrap();
        server.make_all().await;
        assert!(reason().starts_with(&format!("failed: {why}")), "{more}: {}", reason());
        assert_eq!(std::fs::read_dir(server.root.join(FOLDER)).unwrap().count(), 3, "nothing of it stays");
        assert_eq!(server.play(1, |_| {}).await.version_id, 0);
        server.streaming.end_all();
    }
    server.settings.set("streaming.ffmpeg_path", serde_json::json!("ffmpeg")).unwrap();
    server.streaming.make_existing(Files::Library(1), DEVICES).unwrap();
    server.make_all().await;
    assert_eq!(reason(), "ready: ");
    let (places, like) = (
        server.number("SELECT places FROM media_version"),
        server.number("SELECT CAST(1000 * min(likeness, detail) AS INTEGER) FROM media_version"),
    );
    assert!(places >= 4 && like > 800, "{places} places, {like}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_version_is_left_out_for_the_device_it_failed_on_and_for_all_when_different_ones_fail() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    simple(&server.root, "1.mkv", 4);
    server.add(1, "1.mkv", 1);
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    server.streaming.make_existing(Files::Library(1), DEVICES).unwrap();
    server.make_all().await;
    // `tv`: a device of another kind, that says it plays something else.
    let play = async |id: i64, tv: bool, failed: Option<String>| {
        server
            .play(1, |r| {
                (r.viewer.device_id, r.viewer.device) = (Some(id), format!("Device {id}"));
                if tv {
                    r.profile.video.truncate(1);
                }
                r.previous = failed.map(|session_id| Previous { session_id, failed: "decode".into(), detail: None });
            })
            .await
    };
    let fails = async |id: i64, tv: bool| {
        let first = play(id, tv, None).await;
        assert!(first.version_id > 0, "device {id} gets it at first");
        assert_eq!(play(id, tv, Some(first.session_id)).await.version_id, 0);
    };
    let gets = async |id: i64, tv: bool| play(id, tv, None).await.version_id > 0;
    fails(1, false).await;
    assert_eq!((gets(1, false).await, gets(2, false).await, gets(3, true).await), (false, true, true));
    let row = || server.streaming.version_rows(None, None, 10).unwrap().remove(0);
    assert_eq!((row().play_failed, row().failed_on), (false, vec!["Device 1".to_string()]));
    // A second of the same kind: its kind does not get it, others do.
    fails(2, false).await;
    assert_eq!((gets(4, false).await, gets(3, true).await, row().play_failed), (false, true, false));
    fails(3, true).await;
    assert_eq!((gets(5, true).await, row().play_failed), (false, true));
    server.streaming.retry_version(row().id).unwrap();
    assert_eq!((gets(1, false).await, gets(3, true).await, row().failed_on.len()), (true, true, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn versions_of_a_changed_profile_stay_until_somebody_wants_them_anew() {
    if !have_tools() {
        return;
    }
    let mut server = Server::new();
    simple(&server.root, "1.mkv", 4);
    for id in 1..=2 {
        if id > 1 {
            std::fs::copy(server.root.join("1.mkv"), server.root.join("2.mkv")).unwrap();
        }
        server.add(id, &format!("{id}.mkv"), 1);
        server.streaming.read_facts(id, false).await.unwrap();
    }
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    server.streaming.make_existing(Files::Library(1), DEVICES).unwrap();
    server.make_all().await;
    let copied = |server: &Server| server.number("SELECT sum(copied) FROM media_version WHERE state = 'ready'");
    let older = |server: &Server| server.streaming.conversion_profile(DEVICES).unwrap().older;
    assert_eq!((copied(&server), older(&server)), (2, 0));
    let change = |server: &Server, settings: Wanted| {
        let name = "For iPhone, iPad and Mac".to_string();
        server.streaming.save_conversion_profile(Some(DEVICES), &ProfileInput { name, settings }).unwrap();
    };
    // Changed, and changed back: nothing is older then.
    change(&server, Wanted { copy_picture: false, ..Default::default() });
    assert_eq!(older(&server), 2);
    change(&server, Wanted::default());
    assert_eq!(older(&server), 0);
    change(&server, Wanted { copy_picture: false, ..Default::default() });
    server.streaming.look_at_versions().unwrap();
    server.make_all().await;
    assert_eq!((copied(&server), older(&server)), (2, 2), "nothing by itself");

    let estimate = server.streaming.estimate_existing(Files::Older, DEVICES).await.unwrap();
    assert_eq!((estimate.files, estimate.make), (2, 2));
    assert!(estimate.replaces_bytes > 0 && estimate.seconds_low < estimate.seconds_high);
    assert_eq!(server.streaming.make_existing(Files::Older, DEVICES).unwrap(), 2);
    assert_eq!(server.streaming.version_rows(None, Some("waiting"), 10).unwrap().len(), 2);
    // Until then the older one plays, also after a stop in the middle.
    assert!(server.play(1, |_| {}).await.version_id > 0);
    server.streaming.end_all();
    server.db.write().execute_batch("UPDATE media_version SET again = 2 WHERE media_file_id = 1").unwrap();
    server.restart();
    assert!(server.play(1, |_| {}).await.version_id > 0);
    server.streaming.end_all();
    server.make_all().await;
    assert_eq!((copied(&server), older(&server)), (0, 0));
    assert!(server.play(1, |_| {}).await.version_id > 0);
    server.streaming.end_all();

    // One that would be left alone under new settings keeps what it has, with the reason.
    change(&server, Wanted { copy_picture: false, only_smaller: true, quality: 18, ..Default::default() });
    server.streaming.make_existing(Files::Older, DEVICES).unwrap();
    server.make_all().await;
    assert_eq!(server.number("SELECT count(*) FROM media_version WHERE state = 'ready' AND again = 0"), 2);
    let reason = server.text("SELECT reason FROM media_version WHERE media_file_id = 1");
    assert!(reason.is_empty() || reason.starts_with("Not made anew, the older one stays: "), "{reason}");
    assert_eq!(older(&server), 0, "not offered again");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_numbers_come_from_a_test_of_some_files_and_then_from_what_was_made() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let streaming = &server.streaming;
    // Far more than a film of this size usually needs.
    let film = server.root.join("1.mkv");
    let noise = "testsrc2=size=320x180:rate=24:duration=12,noise=alls=40:allf=t";
    ffmpeg(&["-f", "lavfi", "-i", noise, "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p10le"], &film);
    for id in 1..=7 {
        if id > 1 {
            std::fs::copy(&film, server.root.join(format!("{id}.mkv"))).unwrap();
        }
        server.add(id, &format!("{id}.mkv"), 1);
        streaming.read_facts(id, false).await.unwrap();
    }
    streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    let numbers = async || streaming.estimate_existing(Files::Library(1), DEVICES).await.unwrap();
    let before = numbers().await;
    assert_eq!((before.make, before.tested, before.testing), (7, 0, None));
    assert!(before.bytes_high > 4 * before.bytes_low, "nothing is known: {before:?}");
    streaming.test_existing(Files::Library(1), DEVICES).unwrap();
    let since = Instant::now();
    let tested = loop {
        let now = numbers().await;
        if now.testing.is_none() {
            break now;
        }
        assert!(since.elapsed() < Duration::from_secs(240), "{now:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!((tested.tested, tested.made), (5, 0));
    assert!(tested.bytes_high < 2 * tested.bytes_low, "{tested:?}");
    assert_eq!(server.number("SELECT count(*) FROM media_version"), 0, "a test makes nothing");
    streaming.make_existing(Files::Library(1), DEVICES).unwrap();
    server.make_all().await;
    let made = server.number("SELECT sum(size_bytes) * 7 / 5 FROM media_version WHERE state = 'ready'");
    assert!((tested.bytes_low..=tested.bytes_high).contains(&made), "{made} in {tested:?}");
    assert!(before.bytes < made / 2, "the usual number would have been wrong: {before:?}");
    let rest = streaming.estimate_existing(Files::Waiting, DEVICES).await.unwrap();
    assert_eq!((rest.files, rest.made), (2, 5));
    assert!((rest.bytes_low..=rest.bytes_high).contains(&(made * 2 / 7)), "{made} in {rest:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn hlg_that_was_shown_pale_gets_a_version_in_sdr_for_screens_without_hdr() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let film = [
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=640x360:rate=24:duration=8,format=yuv420p10le",
        "-f",
        "lavfi",
        "-i",
        "sine=duration=8",
        "-c:v",
        "libx265",
        "-preset",
        "ultrafast",
        "-x265-params",
        "log-level=error:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc",
        "-c:a",
        "aac",
        "-ac",
        "2",
    ];
    ffmpeg(&film, &server.root.join("1.mkv"));
    server.add(1, "1.mkv", 1);
    assert_eq!(server.number("SELECT count(*) FROM conversion_profile WHERE built_in = 0"), 0);
    // Switched off, nothing is made; and one film is put on the list once.
    server.settings.set("streaming.sdr_versions", serde_json::json!(false)).unwrap();
    server.streaming.want_in_sdr(1).unwrap();
    assert_eq!(server.number("SELECT count(*) FROM media_version"), 0);
    server.settings.set("streaming.sdr_versions", serde_json::json!(true)).unwrap();
    server.streaming.want_in_sdr(1).unwrap();
    server.streaming.want_in_sdr(1).unwrap();
    // The title's own profiles do not ask for it, and it is made all the same.
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    server.streaming.set_library_profiles(1, &[]).unwrap();
    server.make_all().await;
    assert_eq!(server.text("SELECT state FROM media_version"), "ready");
    assert_eq!(server.number("SELECT count(*) FROM conversion_profile WHERE name = 'For screens without HDR'"), 1);

    let screen_without_hdr = |r: &mut StartRequest| r.profile.video.iter_mut().for_each(|v| v.hdr.clear());
    let plain = server.play(1, screen_without_hdr).await;
    assert!(plain.version_id > 0, "{:?}", plain.decision.reasons);
    server.streaming.end(&plain.session_id);
    let versions = server.streaming.versions_of_item(1).await.unwrap();
    assert_eq!(versions.iter().map(|v| v.hdr.as_deref()).collect::<Vec<_>>(), [Some("hlg"), None]);
    // A screen that shows it gets the original.
    assert_eq!(server.play(1, |_| {}).await.version_id, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_device_could_not_play_is_remembered_until_something_changes() {
    if !have_tools() {
        return;
    }
    let mut server = Server::new();
    simple(&server.root, "1.mkv", 6);
    server.add(1, "1.mkv", 1);
    let failed = |s: &Started, how: &str| Previous {
        session_id: s.session_id.clone(),
        failed: how.into(),
        detail: Some("the decoder gave up".into()),
    };
    // An app that plays the file as it is, or says so.
    let start = async |server: &Server, app: &str, previous: Option<Previous>, quality: Option<&str>| {
        let mut profile = Profile { containers: vec!["mkv".into(), "mp4".into()], ..new_device() };
        let ac3 = ar_stream::plan::AudioSupport { codec: "ac3".into(), ..profile.audio[0].clone() };
        profile.audio.push(ac3);
        let request = StartRequest {
            item_id: 1,
            profile,
            previous,
            quality: quality.map(str::to_string),
            viewer: Viewer { device_id: Some(4), device: "A phone".into(), app_version: app.into(), remote: false },
            ..Default::default()
        };
        server.streaming.start(1, request, 0).await
    };
    let minute = |server: &Server, s: &Started| {
        let session = server.streaming.by_id(&s.session_id).unwrap();
        server.streaming.it_plays(&session, Duration::from_secs(61)).unwrap();
    };
    let methods = |s: &Started| (s.decision.method, s.decision.reasons.contains(&"failed_before"));
    let rows = |server: &Server| server.number("SELECT count(*) FROM way_that_played");

    // Every way once, then a plain end.
    let mut s = start(&server, "1", None, None).await.unwrap();
    assert_eq!((methods(&s), s.retry.is_none()), ((Method::Direct, false), true));
    let mut ways = vec![s.decision.method];
    let end = loop {
        match start(&server, "1", Some(failed(&s, "decode")), None).await {
            Ok(next) => s = next,
            Err(e) => break e.to_string(),
        }
        ways.push(s.decision.method);
        assert_eq!(s.retry.as_ref().unwrap().attempt as usize, ways.len());
    };
    assert_eq!(end, format!("This movie does not play on this device. The server tried {} ways.", ways.len()));
    assert_eq!(&ways[..3], &[Method::Direct, Method::Remux, Method::Transcode]);
    assert_eq!(rows(&server), 0, "nothing played, so nothing is known");

    // The next way plays for a minute: the next start begins there, also after a new start of the server.
    let first = start(&server, "1", None, None).await.unwrap();
    let second = start(&server, "1", Some(failed(&first, "open")), None).await.unwrap();
    let said = second.retry.as_ref().unwrap();
    assert_eq!(
        (said.attempt, said.message.as_str()),
        (2, "The file did not play as it is, so the server repackages it.")
    );
    minute(&server, &second);
    server.restart();
    let known = start(&server, "1", None, None).await.unwrap();
    assert_eq!((methods(&known), known.retry.is_none()), ((Method::Remux, true), true));
    // If that fails one day, what failed before is not tried in between, and it is forgotten.
    let after = start(&server, "1", Some(failed(&known, "decode")), None).await.unwrap();
    assert_eq!((methods(&after), rows(&server)), ((Method::Transcode, false), 0));
    minute(&server, &after);
    assert_eq!(methods(&start(&server, "1", None, None).await.unwrap()), (Method::Transcode, true));

    // Another version of the app, another file: tried anew.
    assert_eq!(methods(&start(&server, "2", None, None).await.unwrap()), (Method::Direct, false));
    let again = async |server: &Server| {
        let first = start(server, "2", None, None).await.unwrap();
        minute(server, &start(server, "2", Some(failed(&first, "decode")), None).await.unwrap());
        assert_eq!(methods(&start(server, "2", None, None).await.unwrap()), (Method::Remux, true));
    };
    again(&server).await;
    server.db.write().execute("UPDATE way_that_played SET server_version = '0'", []).unwrap();
    assert_eq!(methods(&start(&server, "2", None, None).await.unwrap()), (Method::Direct, false));
    again(&server).await;
    let large = ["-f", "lavfi", "-i", "testsrc2=size=848x480:rate=24:duration=6", "-c:v", "libx264", "-g", "24"];
    ffmpeg(&[&large[..], &["-preset", "ultrafast", "-pix_fmt", "yuv420p"]].concat(), &server.root.join("1.mkv"));
    assert_eq!(methods(&start(&server, "2", None, None).await.unwrap()), (Method::Direct, false));

    // A person who wants the original gets it, and when it plays the rest is forgotten.
    again(&server).await;
    let original = start(&server, "2", None, Some("original")).await.unwrap();
    assert_eq!((methods(&original), rows(&server)), ((Method::Direct, false), 1));
    minute(&server, &original);
    assert_eq!(rows(&server), 0);
    // Chosen by hand it stays the original.
    let kept = start(&server, "2", Some(failed(&original, "stalled")), Some("original")).await.unwrap();
    assert_eq!((kept.decision.method, &kept.decision.reasons[..]), (Method::Direct, &["stalled"][..]));
    // A stall says nothing about the device.
    let slow = start(&server, "2", Some(failed(&kept, "stalled")), None).await.unwrap();
    assert_eq!((slow.decision.method, slow.decision.video.as_ref().unwrap().height), (Method::Transcode, Some(480)));
    minute(&server, &slow);
    assert_eq!(rows(&server), 0);
}

/// A film of 1080 lines that this device takes as it is, and one sitting with it.
async fn stalls(server: &Server, s: Option<(&Started, &str)>) -> Started {
    let mut profile = Profile { containers: vec!["mkv".into(), "mp4".into()], ..new_device() };
    let ac3 = ar_stream::plan::AudioSupport { codec: "ac3".into(), ..profile.audio[0].clone() };
    profile.audio.push(ac3);
    let previous = s.map(|(s, how)| Previous { session_id: s.session_id.clone(), failed: how.into(), detail: None });
    let request = StartRequest { item_id: 1, profile, previous, start: Some(1.0), ..Default::default() };
    server.streaming.start(1, request, 0).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_smaller_picture_comes_only_for_a_reason_and_becomes_larger_again() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let picture = "testsrc2=size=1920x1080:rate=24:duration=6";
    let sound = "sine=frequency=500:duration=6";
    let args = ["-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", sound, "-c:v", "libx264", "-b:v", "30M"];
    let more = ["-minrate", "30M", "-maxrate", "30M", "-bufsize", "10M", "-x264-params", "nal-hrd=cbr:force-cfr=1"];
    let last = ["-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "24", "-c:a", "ac3"];
    ffmpeg(&[&args[..], &more, &last].concat(), &server.root.join("1.mkv"));
    server.add(1, "1.mkv", 1);
    let now = |s: &Started| (s.decision.method, s.decision.video.as_ref().and_then(|v| v.height));
    let reasons = |s: &Started| s.decision.reasons.clone();
    let session = |s: &Started| server.streaming.by_id(&s.session_id).unwrap();
    let minutes = |s: &Started, n: u64| {
        session(s).record.lock().unwrap().add_played(Duration::from_secs(n * 60));
    };
    let larger = |s: &Started| server.streaming.larger_picture(&session(s)).unwrap();
    // A line that carries `mbit` while the player waits for it.
    let line = |s: &Started, mbit: u64| {
        let (meter, begun) = (session(s).meter.clone(), std::time::Instant::now());
        for second in 0..20 {
            meter.begins(ar_stream::line::Wait::Line, begun + Duration::from_secs(second));
            meter.ends(ar_stream::line::Wait::Line, begun + Duration::from_secs(second + 1));
            meter.sent(mbit * 1_000_000 / 8, begun + Duration::from_secs(second + 1));
        }
    };
    let room = |s: &Started, mbit: u64| session(s).meter.said(mbit * 1_000_000, std::time::Instant::now());

    // Nothing says that the line was slow: the same once more, then all of its lines, then smaller.
    let first = stalls(&server, None).await;
    assert_eq!(first.decision.method, Method::Direct);
    let again = stalls(&server, Some((&first, "stalled"))).await;
    assert_eq!((again.decision.method, reasons(&again)), (Method::Direct, vec!["stalled"]));
    assert_eq!(again.retry.as_ref().unwrap().message, "It kept stopping, so it starts again from here.");
    let full = stalls(&server, Some((&again, "stalled"))).await;
    assert_eq!(now(&full), (Method::Transcode, Some(1080)));
    assert!(reasons(&full).contains(&"stalled") && !reasons(&full).contains(&"previous_failed"));
    server.streaming.end(&full.session_id);

    // The line was: smaller at once, and it says so.
    let first = stalls(&server, None).await;
    line(&first, 7);
    let small = stalls(&server, Some((&first, "stalled"))).await;
    assert_eq!(now(&small), (Method::Transcode, Some(720)));
    assert!(reasons(&small).ends_with(&["stalled", "line_slow"]), "{:?}", reasons(&small));
    assert_eq!(
        small.retry.as_ref().unwrap().message,
        "The connection is too slow for this picture, so it is smaller now."
    );

    // Larger again after five good minutes, when the line has shown room, and not before.
    room(&small, 100);
    minutes(&small, 4);
    assert_eq!(larger(&small), None);
    minutes(&small, 1);
    assert_eq!(larger(&small), Some(1080));
    session(&small).record.lock().unwrap().note_stalls(1);
    assert_eq!(larger(&small), None, "it stood still a moment ago");
    minutes(&small, 5);
    room(&small, 10);
    assert_eq!(larger(&small), None, "the line has no room");
    room(&small, 13);
    assert_eq!(larger(&small), Some(1080), "converted, not the file as it is");
    room(&small, 100);
    let up = stalls(&server, Some((&small, "larger"))).await;
    assert_eq!((up.decision.method, reasons(&up)), (Method::Direct, vec!["larger_again"]));
    assert_eq!(up.retry.as_ref().unwrap().message, "The picture is larger again.");
    // The old one gives what it has until the new picture has arrived, holds no room, and is not listed.
    let listed = || server.streaming.sessions().into_iter().map(|s| s.session_id).collect::<Vec<_>>();
    assert!(session(&small).is_leaving() && session(&small).is_resting());
    assert_eq!(listed(), std::slice::from_ref(&up.session_id));
    server.streaming.housekeeping();
    assert!(server.streaming.by_id(&small.session_id).is_some(), "nothing of the new one was fetched");
    session(&up).meter.piece(false, (0.0, 6.0), 1000);
    server.streaming.housekeeping();
    assert!(server.streaming.by_id(&small.session_id).is_some(), "sound is no picture");
    session(&up).meter.piece(true, (0.0, 6.0), 1000);
    server.streaming.housekeeping();
    assert!(server.streaming.by_id(&small.session_id).is_none());
    assert!(server.streaming.by_id(&up.session_id).is_some());

    // It falls back soon: the next try takes a quarter of an hour, and after that one it stays.
    minutes(&up, 2);
    line(&up, 7);
    let mut small = stalls(&server, Some((&up, "stalled"))).await;
    assert_eq!(now(&small), (Method::Transcode, Some(720)));
    minutes(&small, 14);
    room(&small, 100);
    assert_eq!(larger(&small), None);
    minutes(&small, 1);
    assert_eq!(larger(&small), Some(1080));
    let up = stalls(&server, Some((&small, "larger"))).await;
    line(&up, 7);
    let before = small.session_id.clone();
    assert!(server.streaming.by_id(&before).is_some());
    small = stalls(&server, Some((&up, "stalled"))).await;
    assert!(server.streaming.by_id(&before).is_none(), "the one before goes with the one that took its place");
    minutes(&small, 600);
    room(&small, 100);
    assert_eq!(larger(&small), None);

    // Asked for all the same, or by an app that is late: what plays goes on, as it was.
    let same = stalls(&server, Some((&small, "larger"))).await;
    assert_eq!(now(&same), (Method::Transcode, Some(720)));

    // The player says that it plays; that is as good as a piece of the picture.
    server.streaming.progress(&session(&same), 1.5, false, false).unwrap();
    server.streaming.housekeeping();
    assert!(server.streaming.by_id(&small.session_id).is_some());
    server.streaming.progress(&session(&same), 2.5, false, false).unwrap();
    server.streaming.housekeeping();
    assert!(server.streaming.by_id(&small.session_id).is_none());

    // When nothing can begin in its place, it goes on.
    std::fs::rename(server.root.join("1.mkv"), server.root.join("away.mkv")).unwrap();
    let previous = Previous { session_id: same.session_id.clone(), failed: "larger".into(), detail: None };
    let request = StartRequest { item_id: 1, previous: Some(previous), start: Some(1.0), ..Default::default() };
    assert!(server.streaming.start(1, request, 0).await.is_err());
    assert!(!session(&same).is_leaving() && listed() == std::slice::from_ref(&same.session_id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quality_chosen_by_hand_that_keeps_stopping_is_left_to_the_server() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let args = ["-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=24:duration=6", "-c:v", "libx264", "-g", "24"];
    ffmpeg(&[&args[..], &["-preset", "ultrafast", "-pix_fmt", "yuv420p"]].concat(), &server.root.join("1.mkv"));
    server.add(1, "1.mkv", 1);
    let start = async |quality: &str, version: Option<i64>, limit: u64, s: Option<&Started>| {
        let request = StartRequest {
            item_id: 1,
            profile: Profile { containers: vec!["mkv".into(), "mp4".into()], ..new_device() },
            previous: s.map(|s| Previous { session_id: s.session_id.clone(), failed: "stalled".into(), detail: None }),
            quality: Some(quality.into()),
            version_id: version,
            ..Default::default()
        };
        server.streaming.start(1, request, limit).await.unwrap()
    };
    let now = |s: &Started| (s.decision.method, s.decision.video.as_ref().and_then(|v| v.height));
    let said = |s: &Started| s.retry.as_ref().unwrap().message.clone();
    // Three times 720p, then the file as it is: 720 lines were not too much.
    let first = start("720p", None, 0, None).await;
    let second = start("720p", None, 0, Some(&first)).await;
    let third = start("720p", None, 0, Some(&second)).await;
    for s in [&first, &second, &third] {
        assert_eq!(now(s), (Method::Transcode, Some(720)));
    }
    assert_eq!(said(&third), "It kept stopping, so it starts again from here.");
    // Much was waiting for the viewer when it stopped: it was not the line.
    let session = server.streaming.by_id(&third.session_id).unwrap();
    session.meter.piece(true, (0.0, 100.0), 50_000_000);
    let auto = start("720p", None, 0, Some(&third)).await;
    assert_eq!((auto.decision.method, &auto.decision.reasons[..]), (Method::Direct, &["stalled"][..]));
    assert_eq!(said(&auto), "720p kept stopping, so AlphaReign chooses the quality for now.");
    // The player still sends what was chosen: it stays with the server, which now follows its usual rules.
    let again = start("720p", None, 0, Some(&auto)).await;
    assert_eq!(
        (again.decision.method, said(&again).as_str()),
        (Method::Direct, "It kept stopping, so it starts again from here.")
    );
    let full = start("720p", None, 0, Some(&again)).await;
    assert_eq!(now(&full), (Method::Transcode, Some(1080)));
    // Another choice counts anew, and so does the same one in a new play.
    let other = start("480p", None, 0, Some(&full)).await;
    assert_eq!(other.decision.video.as_ref().unwrap().height, Some(480));
    assert_eq!(now(&start("720p", None, 0, None).await), (Method::Transcode, Some(720)));

    // The original, by both its names.
    for (quality, version) in [("original", None), ("auto", Some(0))] {
        let mut s = start(quality, version, 0, None).await;
        for _ in 0..2 {
            s = start(quality, version, 0, Some(&s)).await;
            assert_eq!(s.decision.method, Method::Direct);
        }
        let auto = start(quality, version, 0, Some(&s)).await;
        assert_eq!(now(&auto), (Method::Transcode, Some(1080)));
        assert_eq!(said(&auto), "The original kept stopping, so AlphaReign chooses the quality for now.");
    }

    // A limit from the settings is none of these choices: it stays.
    let limit = 4_500_000;
    let mut s = start("720p", None, limit, None).await;
    for _ in 0..3 {
        assert!(s.decision.video.as_ref().unwrap().bitrate.unwrap() <= limit);
        s = start("720p", None, limit, Some(&s)).await;
    }
    assert!(said(&s).ends_with("chooses the quality for now."), "{}", said(&s));
    assert!(s.decision.video.as_ref().and_then(|v| v.bitrate).is_some_and(|b| b <= limit), "{:?}", s.decision);
}

/// Half a minute that is not easy to cut: keyframes that later pictures reach across, at uneven places, and a
/// picture that begins after the sound.
fn hard_to_cut(film: &Path, encoder: &[&str], pixels: &str, seconds: u32) {
    let picture = format!("testsrc2=size=320x180:rate=24000/1001:duration={seconds}");
    let sound = format!("sine=frequency=500:duration={seconds}");
    let text = film.with_extension("srt");
    std::fs::write(&text, "1\n00:00:12,000 --> 00:00:14,000\nA line\n").unwrap();
    ffmpeg(
        &[
            &["-itsoffset", "0.3", "-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &sound][..],
            &["-i", text.to_str().unwrap(), "-map", "0", "-map", "1", "-map", "2", "-pix_fmt", pixels],
            encoder,
            &["-c:a", "ac3", "-c:s", "srt"],
        ]
        .concat(),
        film,
    );
    std::fs::remove_file(text).unwrap();
}

const OPEN_H264: [&str; 6] =
    ["-c:v", "libx264", "-preset", "veryfast", "-x264-params", "open-gop=1:keyint=61:bframes=3"];
const OPEN_HEVC: [&str; 6] =
    ["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "log-level=error:open-gop=1:keyint=61:bframes=3"];

/// When each picture or piece of sound of a file is shown, in thousandths of a second.
fn times(film: &Path, stream: &str) -> Vec<i64> {
    let args = ["-v", "error", "-select_streams", stream, "-show_entries", "packet=pts_time", "-of", "csv=p=0"];
    let run = Command::new("ffprobe").args(args).arg(film).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    let time = |l: &str| l.trim_end_matches(',').parse::<f64>().ok().map(|t| (t * 1000.0).round() as i64);
    let mut all: Vec<i64> = text.lines().filter_map(time).collect();
    all.sort_unstable();
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn a_version_is_made_in_pieces_and_a_stop_costs_only_one() {
    if !have_tools() {
        return;
    }
    let mut server = Server::new();
    hard_to_cut(&server.root.join("1.mkv"), &OPEN_H264, "yuv420p10le", 40);
    server.add(1, "1.mkv", 1);
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    server.streaming.make_existing(Files::Title(1), DEVICES).unwrap();
    server.make_all().await;
    let film = made_in(&server.root, 1, DEVICES).join("film.mp4");
    assert_eq!(server.text("SELECT state FROM media_version"), "ready");
    let whole = (times(&film, "v:0"), times(&film, "a:0"), times(&film, "s:0"));
    assert!(whole.0.len() > 950 && !whole.2.is_empty(), "{} pictures", whole.0.len());

    // The same in pieces of ten seconds, stopped twice.
    std::fs::remove_dir_all(film.parent().unwrap()).unwrap();
    server.db.write().execute_batch("UPDATE media_version SET state = 'waiting', folder = NULL").unwrap();
    let working = server.root.join(FOLDER).join(".making-1");
    let piece = |n: usize| working.join(format!(".piece-{n:03}.mp4"));
    let mut first = None;
    for wanted in [0, 2] {
        server.streaming.work_in_pieces_of(10.0);
        let making = tokio::spawn({
            let streaming = server.streaming.clone();
            async move { streaming.make_next_version().await }
        });
        let since = Instant::now();
        while !piece(wanted).exists() {
            assert!(since.elapsed() < Duration::from_secs(120) && !making.is_finished(), "no piece {wanted}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        making.abort();
        let _ = making.await;
        server.restart();
        let written = std::fs::metadata(piece(0)).unwrap().modified().unwrap();
        assert_eq!(*first.get_or_insert(written), written, "the first piece was made again");
    }
    server.streaming.work_in_pieces_of(10.0);
    server.make_all().await;
    assert_eq!(server.text("SELECT state FROM media_version"), "ready");
    let now = (times(&film, "v:0"), times(&film, "a:0"), times(&film, "s:0"));
    // A thousandth for rounding.
    let same = |a: &[i64], b: &[i64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1);
    let moved = now.0.iter().zip(&whole.0).position(|(a, b)| (a - b).abs() > 1);
    assert!(same(&now.0, &whole.0), "{} pictures and not {}, from {moved:?}", now.0.len(), whole.0.len());
    assert!(same(&now.1, &whole.1) && same(&now.2, &whole.2), "sound or text moved");
    let left: Vec<_> = std::fs::read_dir(film.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["film.mp4"]);
    assert!(!working.exists());
    // Half-made pieces of a version nobody wants any more go.
    std::fs::create_dir_all(server.root.join(FOLDER).join(".making-1")).unwrap();
    server.restart();
    assert!(!working.exists());
}

/// How long it takes to read films to their end: AR_FILMS=/a.mkv:/b.mkv, AR_CHIP=1, with --release --ignored --nocapture.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn how_long_reading_a_film_takes() {
    let server = Server::new();
    if std::env::var("AR_CHIP").is_ok() {
        server.settings.set("streaming.hardware", serde_json::json!("auto")).unwrap();
    }
    server.streaming.detect_capabilities().await;
    for film in std::env::var("AR_FILMS").unwrap().split(':') {
        let at = std::time::Instant::now();
        let on_chip = std::sync::atomic::AtomicBool::new(false);
        let keep = |_: &ar_stream::reading::ReadTo| {
            let now = server.streaming.reading().is_some_and(|r| r.on_chip);
            on_chip.store(now, std::sync::atomic::Ordering::Relaxed);
        };
        let wrong = server.streaming.read_to_end(Path::new(film), None, &keep).await.unwrap();
        println!("{film}: {:.1?}, on the chip: {on_chip:?}, wrong: {wrong:?}", at.elapsed());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_file_is_read_to_its_end_in_pieces_and_goes_on_after_a_stop() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    server.streaming.work_in_pieces_of(8.0);
    let read = async |film: &Path, before: Option<ar_stream::reading::ReadTo>| {
        let told = std::sync::Mutex::new(Vec::new());
        let keep = |r: &ar_stream::reading::ReadTo| told.lock().unwrap().push(r.clone());
        let wrong = server.streaming.read_to_end(film, before, &keep).await.unwrap();
        (wrong, told.into_inner().unwrap())
    };
    for (name, encoder) in [("h264.mkv", OPEN_H264), ("hevc.mkv", OPEN_HEVC)] {
        let film = server.root.join(name);
        hard_to_cut(&film, &encoder, "yuv420p", 40);
        let (wrong, told) = read(&film, None).await;
        assert_eq!(wrong, None, "{name}");
        assert_eq!(told.iter().map(|r| r.to as i64).collect::<Vec<_>>()[..4], [8, 16, 24, 32], "{name}");
        let (wrong, rest) = read(&film, Some(told[2].clone())).await;
        assert_eq!((wrong, rest), (None, told[3..].to_vec()), "{name}: it goes on where it was");

        // A hole in the last third, and the end missing.
        let bytes = std::fs::read(&film).unwrap();
        let mut broken = bytes.clone();
        let at = bytes.len() * 7 / 10;
        broken[at..at + 40_000].fill(0);
        std::fs::write(server.root.join("broken.mkv"), &broken).unwrap();
        let (wrong, told) = read(&server.root.join("broken.mkv"), None).await;
        assert!(
            wrong.as_ref().is_some_and(|w| w.starts_with("reading it to its end gave an error")),
            "{name}: {wrong:?}"
        );
        assert!(told.last().is_some_and(|r| (16.0..32.0).contains(&r.to)), "{name}: {told:?}");
        std::fs::write(server.root.join("short.mkv"), &bytes[..bytes.len() / 2]).unwrap();
        let (wrong, _) = read(&server.root.join("short.mkv"), None).await;
        assert!(wrong.is_some(), "{name}");
    }
    // A kind of file without an index.
    let stream = server.root.join("film.ts");
    let film = server.root.join("h264.mkv");
    ffmpeg(&["-i", film.to_str().unwrap(), "-map", "0:v", "-map", "0:a", "-c", "copy"], &stream);
    assert_eq!(read(&stream, None).await.0, None);
    assert!(server.streaming.reading().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_does_not_fit_keeps_no_smaller_one_waiting() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    for id in [1, 2] {
        simple(&server.root, &format!("{id}.mkv"), 4);
        server.add(id, &format!("{id}.mkv"), 1);
        server.streaming.read_facts(id, false).await.unwrap();
    }
    // The first takes more room than any disk has. Nothing of it is written: it only says so,
    // and is so long that its picture is taken over as it is.
    let large = server.root.join("1.mkv");
    std::fs::File::options().write(true).open(&large).unwrap().set_len(4 << 50).unwrap();
    let (size, modified) = facts::file_stamp(&large).unwrap();
    server
        .db
        .write()
        .execute_batch(&format!(
            "UPDATE media_facts SET size_bytes = {size}, modified_at = {modified},
                    facts = json_set(facts, '$.duration', 1e11) WHERE media_file_id = 1;
             UPDATE media_file SET size_bytes = {size} WHERE id = 1;"
        ))
        .unwrap();
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    for id in [1, 2] {
        server.streaming.make_existing(Files::Title(id), DEVICES).unwrap();
    }
    assert!(!server.streaming.make_next_version().await.unwrap());
    assert!(server.streaming.versions_need_room());
    server.make_all().await;
    let state = |file: i64| server.text(&format!("SELECT state FROM media_version WHERE media_file_id = {file}"));
    assert_eq!((state(1).as_str(), state(2).as_str()), ("waiting", "ready"));
    assert!(server.streaming.versions_need_room(), "the first still waits for room");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_gets_full_gets_its_room_back() {
    if !have_tools() {
        return;
    }
    let mut server = Server::new();
    hard_to_cut(&server.root.join("1.mkv"), &OPEN_H264, "yuv420p10le", 40);
    server.add(1, "1.mkv", 1);
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    server.streaming.make_existing(Files::Title(1), DEVICES).unwrap();
    server.streaming.work_in_pieces_of(10.0);
    let working = server.root.join(FOLDER).join(".making-1");
    let making = tokio::spawn({
        let streaming = server.streaming.clone();
        async move { streaming.make_next_version().await }
    });
    let since = Instant::now();
    while !working.join(".piece-000.mp4").exists() {
        assert!(since.elapsed() < Duration::from_secs(120) && !making.is_finished(), "no piece");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    making.abort();
    let _ = making.await;
    server.restart();
    // Meanwhile others filled the disk.
    server.settings.set("storage.min_free_gb", serde_json::json!(100_000)).unwrap();
    assert!(!server.streaming.make_next_version().await.unwrap());
    assert!(server.streaming.versions_need_room());
    assert_eq!(server.text("SELECT state FROM media_version"), "waiting");
    let names: Vec<_> = std::fs::read_dir(&working).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(names, [".plan.json"], "what is as large as a film would have originals deleted");
    // With room again it is made.
    server.settings.set("storage.min_free_gb", serde_json::json!(0)).unwrap();
    server.make_all().await;
    assert_eq!(server.text("SELECT state FROM media_version"), "ready");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_that_moves_while_its_version_is_made_leaves_none_behind() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    simple(&server.root, "1.mkv", 6);
    server.add(1, "1.mkv", 1);
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
           SELECT 2, 'Others', 'movie', 'others', id, 0 FROM quality_profile LIMIT 1;",
        )
        .unwrap();
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    server.streaming.make_existing(Files::Title(1), DEVICES).unwrap();
    server.change_ffmpeg("*film.mp4*", "-i", "-readrate 2");
    let making = tokio::spawn({
        let streaming = server.streaming.clone();
        async move { streaming.make_next_version().await }
    });
    let since = Instant::now();
    while server.streaming.making().is_none_or(|m| m.step != "convert") {
        assert!(since.elapsed() < Duration::from_secs(60) && !making.is_finished());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    server.db.write().execute("UPDATE media_version SET library_id = 2", []).unwrap();
    making.await.unwrap().unwrap();
    assert_eq!(server.text("SELECT state FROM media_version"), "waiting");
    assert!(!made_in(&server.root, 1, DEVICES).exists(), "it would lie in the old library, and nobody would find it");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_version_whose_ffmpeg_was_ended_is_made_later() {
    if !have_tools() {
        return;
    }
    let server = Server::new();
    let data = server.db.path().parent().unwrap();
    server.streaming.set_library_profiles(1, &[DEVICES]).unwrap();
    anime(&server.root, "1.mkv");
    server.add(1, "1.mkv", 1);
    let state = || server.text("SELECT state || ': ' || coalesce(reason, '') FROM media_version");
    // Its font (kept once it was read, so it comes first), a sample, the film, and its picture beside the original's.
    for with in ["dump_attachment", "sample.mp4", "film.mp4", "rawvideo"] {
        server.streaming.make_existing(Files::Library(1), DEVICES).unwrap();
        for signal in ["KILL", "TERM"] {
            killed::kill(&server.settings, data, "ffmpeg", with, signal);
            let made = server.streaming.make_next_version().await;
            assert!(
                !state().starts_with("failed") && !state().starts_with("ready"),
                "{with} {signal}: {made:?} {}",
                state()
            );
        }
        killed::stop(&server.settings);
        server.make_all().await;
        assert_eq!(state(), "ready: ", "{with}");
        server.db.write().execute("DELETE FROM media_version", []).unwrap();
    }
    // Not without end: the third time it has failed, with the reason.
    server.streaming.make_existing(Files::Library(1), DEVICES).unwrap();
    killed::kill(&server.settings, data, "ffmpeg", "film.mp4", "KILL");
    for _ in 0..3 {
        assert!(!state().starts_with("failed"), "{}", state());
        let _ = server.streaming.make_next_version().await;
    }
    assert!(state().starts_with("failed: "), "{}", state());
}
