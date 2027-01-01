//! Small pictures for the bar while seeking, with the real ffmpeg on short invented films whose brightness
//! tells the time: made from single keyframes, from a whole file, or taken from what other programs left.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use ar_db::{Db, Settings};
use ar_stream::{StartRequest, Started, Streaming};

#[cfg(unix)]
mod killed;

/// A film gets brighter by one step a second.
const BRIGHTER: &str = "nullsrc=size=320x180:rate=5:duration=150,geq=lum='20+T':cb=128:cr=128,setsar=1";
const X264: [&str; 6] = ["-c:v", "libx264", "-g", "10", "-preset", "ultrafast"];

fn ffmpeg(args: &[&str], out: &Path) {
    let run = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(out).output().unwrap();
    assert!(run.status.success(), "{args:?}: {}", String::from_utf8_lossy(&run.stderr));
}

/// The brightness in the middle of each picture.
fn brightness(film: &Path) -> Vec<u8> {
    let run = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(film)
        .args(["-vf", "extractplanes=y,crop=16:16,scale=1:1:flags=area", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    run.stdout
}

struct Server {
    db: Db,
    settings: Settings,
    streaming: Streaming,
    root: std::path::PathBuf,
}

impl Server {
    fn new() -> Self {
        let db = Db::open_temp().unwrap();
        let settings = Settings::load(db.clone()).unwrap();
        settings.set("streaming.enabled", serde_json::json!(true)).unwrap();
        settings.set("streaming.hardware", serde_json::json!("none")).unwrap();
        settings.set("storage.min_free_gb", serde_json::json!(1)).unwrap();
        let root = db.path().parent().unwrap().join("library");
        std::fs::create_dir_all(&root).unwrap();
        db.write()
            .execute_batch(
                "INSERT INTO user (id, username, password_hash, role, created_at) VALUES (1, 'sam', '', 'user', 0);
                 INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 1, 'Films', 'movie', 'films', id, 0 FROM quality_profile LIMIT 1;",
            )
            .unwrap();
        let (files, folder) = (db.clone(), root.clone());
        let resolve = move |id: i64| {
            let conn = files.read().ok()?;
            conn.query_row("SELECT path, item_id FROM media_file WHERE id = ?1", [id], |r| {
                Ok((folder.join(r.get::<_, String>(0)?), r.get(1)?))
            })
            .ok()
        };
        let data = db.path().parent().unwrap().to_path_buf();
        let streaming = Streaming::new(db.clone(), settings.clone(), data, Arc::new(resolve));
        Self { db, settings, streaming, root }
    }

    fn text(&self, sql: &str) -> String {
        self.db.read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// A film that is in the library folder already.
    async fn add(&self, id: i64, name: &str) {
        let size = std::fs::metadata(self.root.join(name)).unwrap().len();
        self.db
            .write()
            .execute_batch(&format!(
                "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES ({id}, 'movie', 1, 'Film {id}', 'film {id}', 1);
                 INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES ({id}, {id}, 'movie', 'on_disk', 0);
                 INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES ({id}, {id}, 1, '{name}', {size}, {id});"
            ))
            .unwrap();
        self.streaming.read_facts(id, false).await.unwrap();
    }

    async fn play(&self, item: i64, containers: &[&str]) -> Started {
        let profile = serde_json::from_value(serde_json::json!({
            "containers": containers, "video": [{"codec": "h264"}, {"codec": "hevc"}], "audio": [{"codec": "aac"}]
        }))
        .unwrap();
        self.streaming.start(1, StartRequest { item_id: item, profile, ..Default::default() }, 0).await.unwrap()
    }
}

fn no_ffmpeg() -> bool {
    let there = Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success());
    if !there {
        eprintln!("ffmpeg is not installed; skipped");
    }
    !there
}

/// Another program's index file with a picture every `step` seconds.
fn bif(folder: &Path, step: usize, out: &Path) {
    let rate = format!("select='not(mod(n,{}))',format=yuvj420p", step * 5);
    let parts = folder.join("bif");
    std::fs::create_dir_all(&parts).unwrap();
    // Brighter by forty, to tell these from the film's own.
    let film = BRIGHTER.replace("20+T", "60+T");
    ffmpeg(
        &["-f", "lavfi", "-i", &film, "-vf", &rate, "-fps_mode", "passthrough", "-start_number", "0"],
        &parts.join("%d.jpg"),
    );
    let pictures: Vec<Vec<u8>> =
        (0..150 / step).map(|n| std::fs::read(parts.join(format!("{n}.jpg"))).unwrap()).collect();
    let mut head = vec![0x89, b'B', b'I', b'F', 13, 10, 26, 10];
    for n in [0, pictures.len() as u32, step as u32 * 1000] {
        head.extend(n.to_le_bytes());
    }
    head.resize(64, 0);
    let mut at = 64 + (pictures.len() + 1) * 8;
    for (n, p) in pictures.iter().enumerate() {
        head.extend((n as u32).to_le_bytes());
        head.extend((at as u32).to_le_bytes());
        at += p.len();
    }
    head.extend(u32::MAX.to_le_bytes());
    head.extend((at as u32).to_le_bytes());
    head.extend(pictures.concat());
    std::fs::write(out, head).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_film_gets_its_pictures_whatever_it_is() {
    if no_ffmpeg() {
        return;
    }
    let server = Server::new();
    let film = |name: &str| server.root.join(name);
    let bright = ["-f", "lavfi", "-i", BRIGHTER];
    let of = |how: &[&'static str]| [bright.as_slice(), how].concat();
    ffmpeg(&of(&X264), &film("a.mkv"));
    ffmpeg(&of(&X264), &film("b.mp4"));
    // Nothing says where its keyframes are.
    ffmpeg(&of(&["-c:v", "mpeg4", "-g", "10", "-q:v", "3"]), &film("c.avi"));
    ffmpeg(&of(&["-c:v", "libx264", "-bf", "2", "-g", "50"]), &film("d.ts"));
    // Shown wider than it is stored.
    ffmpeg(&of(&["-vf", "setsar=4/3", "-c:v", "libx264", "-g", "10"]), &film("e.mkv"));
    // Pictures of other programs beside them.
    ffmpeg(&of(&X264), &film("f.mkv"));
    bif(&server.root, 5, &film("f.bif"));
    ffmpeg(&of(&X264), &film("g.mkv"));
    std::fs::create_dir_all(film("g.trickplay/320 - 4x3")).unwrap();
    let sheets = format!("{},select='not(mod(n,50))',tile=4x3,format=yuvj420p", BRIGHTER.replace("20+T", "60+T"));
    ffmpeg(
        &["-f", "lavfi", "-i", &sheets, "-fps_mode", "passthrough", "-start_number", "0"],
        &film("g.trickplay/320 - 4x3/%d.jpg"),
    );
    // Those of another film: too short.
    ffmpeg(&of(&X264), &film("h.mkv"));
    let short = std::fs::read(film("f.bif")).unwrap();
    std::fs::write(film("h.bif"), &short[..short.len() / 2]).unwrap();
    // HDR.
    ffmpeg(
        &of(&[
            "-c:v",
            "libx265",
            "-pix_fmt",
            "yuv420p10le",
            "-preset",
            "ultrafast",
            "-x265-params",
            "log-level=none:keyint=10:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:hdr10=1",
        ]),
        &film("i.mkv"),
    );
    let names = ["a.mkv", "b.mp4", "c.avi", "d.ts", "e.mkv", "f.mkv", "g.mkv", "h.mkv", "i.mkv"];
    for (n, name) in names.iter().enumerate() {
        server.add(n as i64 + 1, name).await;
    }
    while server.streaming.picture_now().await.unwrap() {}
    let ways = server.text("SELECT group_concat(state || ' ' || coalesce(source, error), ', ') FROM (SELECT * FROM preview ORDER BY media_file_id)");
    assert_eq!(
        ways,
        "done index, done index, done whole, done whole, done index, done bif, done trickplay, done index, done index"
    );
    for (n, name) in names.iter().enumerate() {
        let id = n as i64 + 1;
        let told = server.streaming.previews(id, "/x", false).unwrap();
        let high = if *name == "e.mkv" { 136 } else { 180 };
        assert_eq!((told.count, told.interval, told.width, told.height), (15, 10.0, 320, high), "{name}");
        let seen = brightness(&server.streaming.preview_film(id).unwrap());
        assert_eq!(seen.len(), 15, "{name}");
        if *name == "i.mkv" {
            assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen[14] > seen[0] + 30, "{name}: {seen:?}");
            continue;
        }
        let begins = if name.starts_with(['f', 'g']) { 60 } else { 20 };
        for (k, bright) in seen.iter().enumerate() {
            let wanted = begins + 10 * k as i32;
            assert!((*bright as i32 - wanted).abs() <= 6, "{name}, picture {k}: {seen:?}");
        }
    }
    assert!(!server.root.parent().unwrap().join("previews/.making.mp4").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn players_get_them_and_a_library_can_go_without() {
    if no_ffmpeg() {
        return;
    }
    let server = Server::new();
    let streaming = &server.streaming;
    let sound = ["-f", "lavfi", "-i", BRIGHTER, "-f", "lavfi", "-i", "sine=duration=150", "-c:a", "aac"];
    ffmpeg(&[sound.as_slice(), &X264].concat(), &server.root.join("a.mkv"));
    server.add(1, "a.mkv").await;
    let before = server.play(1, &["mp4"]).await;
    assert_eq!(before.previews, None);
    streaming.end(&before.session_id);

    // Not by day, nor while somebody watches.
    let set = |key: &str, value: serde_json::Value| server.settings.set(key, value).unwrap();
    let hour = chrono::Timelike::hour(&chrono::Local::now());
    set("streaming.night_from_hour", ((hour + 3) % 24).into());
    set("streaming.night_to_hour", ((hour + 5) % 24).into());
    assert_eq!(streaming.previews_wait_for(), Some("night"));
    assert!(!streaming.night_work().await.unwrap());
    set("streaming.night_from_hour", hour.into());
    set("streaming.night_to_hour", ((hour + 2) % 24).into());
    let watched = server.play(1, &["mkv"]).await;
    assert_eq!(streaming.previews_wait_for(), Some("playback"));
    assert!(!streaming.night_work().await.unwrap());
    streaming.end(&watched.session_id);
    assert_eq!(streaming.versions_wait_for(), None);
    assert!(streaming.night_work().await.unwrap());
    assert_eq!(streaming.versions_wait_for(), Some("night"), "the small work first");
    assert!(!streaming.night_work().await.unwrap());
    assert_eq!(streaming.versions_wait_for(), None, "then the large");

    // As it is, and through a playlist.
    let direct = server.play(1, &["mkv"]).await;
    let told = direct.previews.unwrap();
    let base = direct.urls.file.clone().unwrap().trim_end_matches("/file").to_string();
    assert_eq!(told.url, format!("{base}/previews/{{n}}.jpg"));
    assert_eq!(told.playlist, Some(format!("{base}/previews/index.m3u8")));
    let hls = server.play(1, &["mp4"]).await;
    let token = hls.urls.hls.clone().unwrap().split('/').nth(2).unwrap().to_string();
    let master = streaming.by_token(&token).unwrap().master.clone();
    let line = master.lines().find(|l| l.starts_with("#EXT-X-I-FRAME-STREAM-INF:")).unwrap();
    assert!(
        line.contains("CODECS=\"avc1.") && line.contains("RESOLUTION=320x180,URI=\"previews/index.m3u8\""),
        "{line}"
    );
    streaming.end(&direct.session_id);
    streaming.end(&hls.session_id);

    // The playlist names every byte of the small film, and what it names can be shown.
    let list = streaming.preview_playlist(1).unwrap();
    let film = std::fs::read(streaming.preview_film(1).unwrap()).unwrap();
    let range = |text: &str| -> (usize, usize) {
        let (long, at) = text.trim_matches('"').split_once('@').unwrap();
        (at.parse().unwrap(), long.parse().unwrap())
    };
    let head = range(list.split("BYTERANGE=").nth(1).unwrap().lines().next().unwrap());
    let parts: Vec<_> = list.lines().filter_map(|l| l.strip_prefix("#EXT-X-BYTERANGE:")).map(range).collect();
    assert_eq!(parts.len(), 15);
    assert_eq!(head.1, parts[0].0);
    assert!(parts.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0));
    let alone = server.root.join("alone.mp4");
    let (at, long) = parts[7];
    std::fs::write(&alone, [&film[..head.1], &film[at..at + long]].concat()).unwrap();
    let seen = brightness(&alone);
    assert!(seen.len() == 1 && (seen[0] as i32 - 90).abs() <= 6, "{seen:?}");

    // The sheet, and none after the last.
    let sheet = streaming.preview_sheet(1, 0).await.unwrap();
    let size = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=width,height", "-of", "csv=p=0"])
        .arg(&sheet)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&size.stdout).trim(), "3200,1800");
    assert!(streaming.preview_sheet(1, 1).await.is_err());

    // Another film in its place: the old pictures are not shown, and it gets its own.
    let shorter = [sound.as_slice(), &X264, &["-t", "95"]].concat();
    ffmpeg(&shorter, &server.root.join("a.mkv"));
    streaming.read_facts(1, true).await.unwrap();
    assert_eq!(streaming.previews(1, "", false), None);
    assert!(streaming.picture_now().await.unwrap());
    assert_eq!(streaming.previews(1, "", false).unwrap().count, 10);

    let counts = streaming.preview_counts().unwrap();
    assert_eq!((counts.len(), counts[0].on, counts[0].files, counts[0].done, counts[0].failed), (1, true, 1, 1, 0));
    assert!(counts[0].bytes > 1000);
    streaming.set_library_previews(1, false).unwrap();
    assert_eq!(streaming.previews(1, "", false), None);
    let folder = server.root.parent().unwrap().join("previews");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "they are gone from the disk");
    assert!(!streaming.picture_now().await.unwrap());
    streaming.set_library_previews(1, true).unwrap();
    assert!(streaming.picture_now().await.unwrap());

    // Damaged after its head was read: looked at once, and one on a disk that is off another night.
    std::fs::copy(server.root.join("a.mkv"), server.root.join("c.mkv")).unwrap();
    server.add(3, "c.mkv").await;
    let when = std::fs::metadata(server.root.join("c.mkv")).unwrap().modified().unwrap();
    let long = std::fs::metadata(server.root.join("c.mkv")).unwrap().len();
    std::fs::write(server.root.join("c.mkv"), vec![0; long as usize]).unwrap();
    std::fs::File::options().write(true).open(server.root.join("c.mkv")).unwrap().set_modified(when).unwrap();
    std::fs::copy(server.root.join("a.mkv"), server.root.join("d.mkv")).unwrap();
    server.add(4, "d.mkv").await;
    std::fs::remove_file(server.root.join("d.mkv")).unwrap();
    while streaming.picture_now().await.unwrap() {}
    let counts = streaming.preview_counts().unwrap().remove(0);
    assert_eq!((counts.files, counts.done, counts.failed), (3, 1, 1));
}

#[test]
fn what_is_watched_and_new_comes_first() {
    let server = Server::new();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let old = now - 300 * 86_400;
    let conn = server.db.write();
    conn.execute_batch(
        "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES
           (1, 'series', 1, 'Often watched', 'a', 1), (2, 'series', 1, 'Sometimes', 'b', 1), (3, 'series', 1, 'Never', 'c', 1);",
    )
    .unwrap();
    // Two old episodes and then two of each series; the last of the third is new.
    for id in 1..=9 {
        let (title, added) = ((id - 1) / 3 + 1, if id == 9 { now - 86_400 } else { old + id });
        conn.execute_batch(&format!(
            "INSERT INTO item (id, title_id, kind, season_number, episode_number, state, state_changed_at)
               VALUES ({id}, {title}, 'episode', 1, {id}, 'on_disk', 0);
             INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES ({id}, {id}, 1, '{id}', 1, {added});
             INSERT INTO media_facts (media_file_id, size_bytes, modified_at, facts, read_at) VALUES ({id}, 1, 1, '{{}}', 1);"
        ))
        .unwrap();
    }
    // The first of the first was seen, the last of the second is begun.
    let play = "INSERT INTO play (user_id, item_id, title_id, title_name, started_at, ended_at, from_position, to_position, method, device)";
    conn.execute_batch(&format!(
        "INSERT INTO watch_state (user_id, item_id, played_at) VALUES (1, 1, {now});
         INSERT INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (1, 6, 500, 1000, {now});
         {play} VALUES (1, 1, 1, 'a', {now}, {now}, 0, 1, 'direct', 'tv'), (1, 1, 1, 'a', {now}, {now}, 0, 1, 'direct', 'tv'),
                       (1, 6, 2, 'b', {now}, {now}, 0, 1, 'direct', 'tv');"
    ))
    .unwrap();
    drop(conn);
    assert_eq!(server.streaming.files_to_picture(20).unwrap(), [9, 6, 3, 2, 5, 4, 8, 7, 1]);

    // Facts come first: files on a disk that is off do not keep the others waiting.
    server.db.write().execute_batch("DELETE FROM media_facts").unwrap();
    std::fs::write(server.root.join("2"), "x").unwrap();
    std::fs::write(server.root.join("1"), "x").unwrap();
    assert_eq!(server.streaming.files_to_read(1).unwrap(), [2]);
    assert_eq!(server.streaming.files_to_read(5).unwrap(), [2, 1]);
}

/// How long the pictures of a film take, and their size: AR_FILMS=/a.mkv:/b.mkv, with --release --ignored --nocapture.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn how_long_a_film_takes() {
    let server = Server::new();
    for (n, film) in std::env::var("AR_FILMS").unwrap().split(':').enumerate() {
        let id = n as i64 + 1;
        std::os::unix::fs::symlink(film, server.root.join(format!("{id}.mkv"))).unwrap();
        server.add(id, &format!("{id}.mkv")).await;
        server.streaming.detect_capabilities().await;
        let at = std::time::Instant::now();
        assert!(server.streaming.picture_now().await.unwrap());
        let took = at.elapsed();
        let told = server.streaming.previews(id, "", false).unwrap();
        let bytes = std::fs::metadata(server.streaming.preview_film(id).unwrap()).unwrap().len();
        let at = std::time::Instant::now();
        let sheet = server.streaming.preview_sheet(id, 0).await.unwrap();
        println!(
            "film {id}: {} pictures in {took:.1?}, {} KB; the sheets in {:.1?}, one is {} KB; {}",
            told.count,
            bytes / 1000,
            at.elapsed(),
            std::fs::metadata(sheet).unwrap().len() / 1000,
            server.text("SELECT coalesce(source, error) FROM preview ORDER BY media_file_id DESC LIMIT 1")
        );
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_film_whose_ffmpeg_was_ended_gets_its_pictures_later() {
    if no_ffmpeg() {
        return;
    }
    let server = Server::new();
    let data = server.db.path().parent().unwrap();
    let args = [&["-f", "lavfi", "-i", BRIGHTER][..], &X264].concat();
    ffmpeg(&args, &server.root.join("1.mkv"));
    server.add(1, "1.mkv").await;
    let noted = || server.text("SELECT CAST(count(*) AS TEXT) FROM preview");
    for signal in ["KILL", "TERM", "SEGV"] {
        killed::kill(&server.settings, data, "ffmpeg", ".making-", signal);
        for _ in 0..if signal == "TERM" { 4 } else { 1 } {
            assert!(server.streaming.picture_now().await.is_err(), "{signal}");
            assert_eq!(noted(), "0", "{signal}");
        }
    }
    killed::stop(&server.settings);
    assert!(server.streaming.picture_now().await.unwrap());
    assert_eq!(server.text("SELECT CAST(count(*) AS TEXT) FROM preview WHERE error IS NULL"), "1");

    // Not without end: the third time it is written down.
    std::fs::copy(server.root.join("1.mkv"), server.root.join("2.mkv")).unwrap();
    server.add(2, "2.mkv").await;
    killed::kill(&server.settings, data, "ffmpeg", ".making-", "KILL");
    assert!(server.streaming.picture_now().await.is_err());
    assert!(server.streaming.picture_now().await.is_err());
    assert!(server.streaming.picture_now().await.unwrap());
    assert_eq!(noted(), "2");
}
