//! Kept versions with the real ffmpeg, on short invented films: what is in them, what a device gets,
//! what is made first, and what happens when somebody watches, the server stops or the disk is full.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ar_db::{Db, Settings};
use ar_stream::command::SubtitleFormat;
use ar_stream::plan::Method;
use ar_stream::versions::{FOLDER, SIDE};
use ar_stream::{Previous, StartRequest, Started, Streaming, facts};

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
            &["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p10le", "-g", "48", "-bf", "0"],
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
    assert_eq!(server.text("SELECT state || coalesce(reason, '') FROM media_version"), "ready");

    let folder = made_in(&server.root, 1, DEVICES);
    let made = facts::probe(Path::new("ffprobe"), &folder.join("film.mp4")).await.unwrap();
    let video = made.video().unwrap();
    assert_eq!((video.codec.as_str(), video.bit_depth), ("hevc", Some(10)));
    let sound: Vec<_> = made.audio().map(|a| (a.codec.as_str(), a.channels, a.language.as_deref())).collect();
    let (japanese, english) = (Some("jpn"), Some("eng"));
    assert_eq!(sound, [("eac3", Some(6), japanese), ("aac", Some(2), japanese), ("aac", Some(2), english)]);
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

    // A version that does not play is not tried again, by nobody.
    let previous = Previous { session_id: again.session_id.clone(), failed: "decode".into(), detail: None };
    let next = server.play(1, |r| r.previous = Some(previous)).await;
    assert_eq!((next.version_id, next.versions.len()), (0, 1));
    assert_eq!(server.play(1, |_| {}).await.version_id, 0);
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
    assert_eq!(server.streaming.make_existing(None, Some(1), DEVICES).unwrap(), 1);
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
    let estimate = streaming.estimate_existing(Some(1), None, DEVICES).await.unwrap();
    assert_eq!((estimate.files, estimate.make, estimate.unread), (7, 7, 0));
    assert!(estimate.bytes > 0 && estimate.seconds > 0 && estimate.free_bytes.is_some());

    assert_eq!(streaming.make_existing(Some(1), None, DEVICES).unwrap(), 7);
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

    // A film that is gone keeps its version for a day, one that was replaced gets a new one.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let set = |sql: &str| server.db.write().execute_batch(sql).unwrap();
    set(&format!(
        "UPDATE media_file SET deleted_at = {} WHERE id = 1; UPDATE media_file SET deleted_at = {} WHERE id = 2",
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
    streaming.look_at_versions().unwrap();
    let there = |id: i64| made_in(&server.root, id, DEVICES).exists();
    assert_eq!((there(1), there(2), there(3)), (true, false, false));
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
    // Slow enough to look at it: the encoder gets the film at a quarter of the speed of watching.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = server.db.path().parent().unwrap();
        let slow = "#!/bin/sh
case \"$*\" in *film.mp4*)
  for a do shift; if [ \"$a\" = -i ]; then set -- \"$@\" -readrate 2; fi; set -- \"$@\" \"$a\"; done;;
esac
exec ffmpeg \"$@\"
";
        for (name, text) in [("slow-ffmpeg", slow), ("ffprobe", "#!/bin/sh\nexec ffprobe \"$@\"\n")] {
            std::fs::write(dir.join(name), text).unwrap();
            std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = dir.join("slow-ffmpeg").to_string_lossy().into_owned();
        server.settings.set("streaming.ffmpeg_path", serde_json::json!(path)).unwrap();
    }
    server.streaming.make_existing(None, Some(1), DEVICES).unwrap();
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
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let before = server.streaming.making().unwrap().progress;
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert_eq!(server.streaming.making().unwrap().progress, before);
            server.streaming.end(&play.session_id);
            tokio::time::sleep(Duration::from_millis(2000)).await;
            let after = server.streaming.making().map(|m| (m.step != step, m.progress));
            assert!(after.is_some_and(|(next, progress)| next || progress > before), "{after:?} after {before}");
        }
        making.abort();
        let _ = making.await;
        assert_eq!(server.text("SELECT state FROM media_version"), "making");
        assert!(server.root.join(FOLDER).join(".making-1").exists());
        server.restart();
        assert_eq!(server.text("SELECT state FROM media_version"), "waiting");
        assert!(!server.root.join(FOLDER).join(".making-1").exists());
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
    server.streaming.make_existing(Some(1), None, SMALLER).unwrap();
    // One title chooses to have none: it does not wait any more.
    server.streaming.set_title_profiles(2, Some(&[])).unwrap();
    assert_eq!(server.number("SELECT count(*) FROM media_version"), 1);
    server.streaming.set_title_profiles(2, None).unwrap();
    server.streaming.make_existing(Some(1), None, SMALLER).unwrap();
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
    assert_eq!(std::fs::read_dir(server.root.join(FOLDER)).unwrap().count(), 1, "nothing half-made stays");
}
