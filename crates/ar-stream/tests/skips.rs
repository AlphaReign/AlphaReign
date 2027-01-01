//! The opening and the credits of a season found by their sound, with the real ffmpeg on short invented
//! episodes, and what a player is told of them.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ar_db::{Db, Settings};
use ar_stream::skips::{Found, Question};
use ar_stream::{StartRequest, Started, Streaming};

#[cfg(unix)]
mod killed;

const RATE: usize = 16_000;

/// Chords that change every quarter to half a second, another tune for every `seed`.
fn tune(seed: u64, seconds: usize) -> Vec<i16> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1 << 24) as f32
    };
    let mut out = Vec::new();
    while out.len() < seconds * RATE {
        let notes: [f32; 5] = std::array::from_fn(|_| 300.0 * 6.0_f32.powf(random()));
        for n in 0..(RATE as f32 * (0.25 + 0.25 * random())) as usize {
            let t = n as f32 / RATE as f32;
            let sum: f32 = notes.iter().map(|f| (t * f * std::f32::consts::TAU).sin()).sum();
            out.push((sum * (-3.0 * t).exp() * 3000.0 + (random() - 0.5) * 300.0) as i16);
        }
    }
    out.truncate(seconds * RATE);
    out
}

/// An episode of 150 seconds: 30 seconds of opening from `at` on, credits of 25 seconds from 115 on, and a
/// scene after them.
fn episode(path: &Path, own: u64, at: usize) {
    let parts = [tune(own, at), tune(900, 30), tune(own + 50, 85 - at), tune(901, 25), tune(own + 70, 10)];
    let raw = path.with_extension("pcm");
    let bytes: Vec<u8> = parts.concat().iter().flat_map(|s| s.to_le_bytes()).collect();
    std::fs::write(&raw, bytes).unwrap();
    let rate = RATE.to_string();
    let run = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=5:duration=150"])
        .args(["-f", "s16le", "-ar", &rate, "-ac", "1", "-i"])
        .arg(&raw)
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "64k"])
        .arg(path)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    std::fs::remove_file(raw).unwrap();
}

struct Server {
    db: Db,
    settings: Settings,
    streaming: Streaming,
}

impl Server {
    fn number(&self, sql: &str) -> i64 {
        self.db.read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    async fn add(&self, root: &Path, id: i64, at: usize) {
        let name = format!("{id}.mkv");
        episode(&root.join(&name), id as u64 * 10, at);
        let size = std::fs::metadata(root.join(&name)).unwrap().len();
        self.db
            .write()
            .execute_batch(&format!(
                "INSERT INTO item (id, title_id, kind, season_number, episode_number, state, state_changed_at)
                   VALUES ({id}, 1, 'episode', 1, {id}, 'on_disk', 0);
                 INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at)
                   VALUES ({id}, {id}, 1, '{name}', {size}, {id});"
            ))
            .unwrap();
        self.streaming.read_facts(id, false).await.unwrap();
    }

    async fn play(&self, item: i64) -> Started {
        let profile = serde_json::from_value(serde_json::json!({
            "containers": ["mkv", "mp4"], "video": [{"codec": "h264"}], "audio": [{"codec": "aac"}]
        }))
        .unwrap();
        let request = StartRequest { item_id: item, profile, ..Default::default() };
        self.streaming.start(1, request, 0).await.unwrap()
    }
}

/// A server with a series that has no episode yet, and the folder for them.
fn series() -> (Server, PathBuf) {
    let db = Db::open_temp().unwrap();
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("streaming.enabled", serde_json::json!(true)).unwrap();
    settings.set("streaming.hardware", serde_json::json!("none")).unwrap();
    let root = db.path().parent().unwrap().join("library");
    std::fs::create_dir_all(&root).unwrap();
    db.write()
        .execute_batch(
            "INSERT INTO user (id, username, password_hash, role, created_at) VALUES (1, 'sam', '', 'user', 0);
             INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
               SELECT 1, 'Series', 'series', 'series', id, 0 FROM quality_profile LIMIT 1;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'series', 1, 'A series', 'a', 1);
             INSERT INTO external_id (title_id, source, value) VALUES (1, 'tmdb_tv', '77');",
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
    (Server { db, settings, streaming }, root)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_opening_and_the_credits_of_a_season_are_found_by_their_sound() {
    if !Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("ffmpeg is not installed; skipped");
        return;
    }
    let (server, root) = series();

    server.add(&root, 1, 20).await;
    assert!(!server.streaming.listen_now().await.unwrap(), "one alone has nothing to be compared with");
    server.add(&root, 2, 4).await;
    server.add(&root, 3, 27).await;

    // By day, while somebody watches, and switched off: nothing.
    let set = |key: &str, value: serde_json::Value| server.settings.set(key, value).unwrap();
    let hour = chrono::Timelike::hour(&chrono::Local::now());
    set("streaming.night_from_hour", hour.into());
    set("streaming.night_to_hour", ((hour + 2) % 24).into());
    let watched = server.play(1).await;
    assert!(watched.marks.is_empty());
    assert!(!server.streaming.listen_to_next().await.unwrap());
    server.streaming.end(&watched.session_id);
    set("streaming.skip_by_sound", false.into());
    assert!(!server.streaming.listen_to_next().await.unwrap());
    set("streaming.skip_by_sound", true.into());

    // One after another.
    for left in [2, 1, 0] {
        assert!(server.streaming.listen_to_next().await.unwrap());
        assert_eq!(server.number("SELECT count(*) FROM media_facts WHERE sound_marks IS NULL"), left);
    }
    assert!(!server.streaming.listen_to_next().await.unwrap());
    for (item, at) in [(1, 20.0), (2, 4.0), (3, 27.0)] {
        let started = server.play(item).await;
        let found: Vec<_> = started.marks.iter().map(|m| (m.kind, m.source)).collect();
        assert_eq!(found, [("intro", "sound"), ("credits", "sound")], "{item}");
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1.0, "{a} and not {b} in {:?}", started.marks);
        let (intro, credits) = (&started.marks[0], &started.marks[1]);
        near(intro.start, at);
        near(intro.end, at + 30.0);
        near(credits.start, 115.0);
        near(credits.end, 140.0);
        assert_eq!((intro.to, credits.to), (Some(intro.end), None), "ten seconds more are the rest of the credits");
        server.streaming.end(&started.session_id);
    }

    // The next episode a week later: only that one is listened to, and it is compared with the last ones.
    server.add(&root, 4, 11).await;
    assert!(server.streaming.listen_to_next().await.unwrap());
    let fourth = server.play(4).await;
    assert!((fourth.marks[0].start - 11.0).abs() < 1.0, "{:?}", fourth.marks);
    assert_eq!(std::fs::read_dir(server.streaming.cache_dir().join("sound")).unwrap().count(), 3);

    // Who leaves in the credits for the next episode has seen it; who leaves before them has not.
    let session = server.streaming.by_id(&fourth.session_id).unwrap();
    assert!(!server.streaming.progress(&session, 118.0, false, false).unwrap());
    assert!(!server.streaming.progress(&session, 60.0, false, true).unwrap());
    assert!(server.streaming.progress(&session, 118.0, false, true).unwrap());
    server.streaming.end_all();

    // At the end by mistake, and back: the place counts again. A late report from the credits does not.
    let started = server.play(2).await;
    let session = server.streaming.by_id(&started.session_id).unwrap();
    let place = || server.streaming.position(1, 2).unwrap().map(|p| p.position);
    assert!(server.streaming.progress(&session, 149.0, false, false).unwrap());
    assert!(!server.streaming.progress(&session, 131.0, false, false).unwrap());
    assert_eq!(place(), None);
    assert!(!server.streaming.progress(&session, 12.0, false, false).unwrap());
    assert_eq!(place(), Some(12.0));
    server.streaming.end_all();

    // The person's choice, and what nobody chose.
    let sql = r#"UPDATE user SET preferences = '{"skip": {"intro": "always", "recap": "sometimes"}}'"#;
    server.db.write().execute(sql, []).unwrap();
    let skip = serde_json::to_value(server.play(1).await.skip).unwrap();
    assert_eq!(skip, serde_json::json!({"recap": "ask", "intro": "always", "credits": "ask", "preview": "ask"}));

    // A service outside: never by itself, and only for what is not known here.
    assert_eq!(server.streaming.next_question().unwrap(), None);
    set("streaming.skip_service", true.into());
    assert_eq!(server.streaming.next_question().unwrap(), None, "everything is known");
    server
        .db
        .write()
        .execute("UPDATE media_facts SET sound_marks = '[]', service_at = NULL WHERE media_file_id = 2", [])
        .unwrap();
    let question = server.streaming.next_question().unwrap().unwrap();
    assert_eq!(
        question,
        Question { media_file_id: 2, tmdb_id: 77, episode: Some((1, 2)), duration: question.duration }
    );
    let answer = [Found { kind: "intro".into(), start: 3.0, end: 34.0 }];
    server.streaming.keep_answer(2, &answer).unwrap();
    assert_eq!(server.streaming.next_question().unwrap(), None);
    assert_eq!(server.play(2).await.marks[0].source, "service");
    // Switched off again, what it said is not used.
    set("streaming.skip_service", false.into());
    assert!(server.play(2).await.marks.is_empty());

    // Another file in its place: what was found was about the old one.
    episode(&root.join("1.mkv"), 500, 9);
    server.streaming.read_facts(1, false).await.unwrap();
    assert_eq!(server.number("SELECT sound_marks IS NULL FROM media_facts WHERE media_file_id = 1"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_away_holds_up_no_other() {
    if !Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("ffmpeg is not installed; skipped");
        return;
    }
    let (server, root) = series();
    for (id, at) in [(1, 20), (2, 4), (3, 27), (4, 11)] {
        server.add(&root, id, at).await;
    }
    let hour = chrono::Timelike::hour(&chrono::Local::now());
    server.settings.set("streaming.night_from_hour", hour.into()).unwrap();
    server.settings.set("streaming.night_to_hour", ((hour + 2) % 24).into()).unwrap();
    for away in [1, 4] {
        std::fs::remove_file(root.join(format!("{away}.mkv"))).unwrap();
    }
    let mut looks = 0;
    while server.streaming.listen_to_next().await.unwrap() {
        looks += 1;
        assert!(looks < 10, "it never ends");
    }
    let heard = "SELECT count(*) FROM media_facts WHERE sound_marks IS NOT NULL AND media_file_id IN (2, 3)";
    assert_eq!(server.number(heard), 2);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_episode_whose_ffmpeg_was_ended_is_listened_to_again() {
    if !Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("ffmpeg is not installed; skipped");
        return;
    }
    let (server, root) = series();
    for (id, at) in [(1, 20), (2, 4)] {
        server.add(&root, id, at).await;
    }
    let data = server.db.path().parent().unwrap().to_path_buf();
    let heard = || server.number("SELECT count(*) FROM media_facts WHERE sound_marks IS NOT NULL");
    for signal in ["KILL", "SEGV"] {
        killed::kill(&server.settings, &data, "ffmpeg", "1.mkv", signal);
        assert!(server.streaming.listen_now().await.is_err(), "{signal}");
        assert_eq!(heard(), 0, "{signal}");
    }
    killed::stop(&server.settings);
    while server.streaming.listen_now().await.unwrap() {}
    assert_eq!(heard(), 2);
    assert_eq!(server.number("SELECT count(*) FROM media_facts WHERE sound_marks LIKE '%intro%'"), 2);
}
