//! ar-bench: measures streaming on this machine, AlphaReign against Jellyfin, with the same
//! generated files and the same browser player.
//!
//!   ar-bench media DIR                 make the test files in DIR/media/Movies
//!   ar-bench alphareign-up DIR BINARY  start AlphaReign on port 8383 with those files
//!   ar-bench jellyfin-up DIR           start Jellyfin in Docker on port 8096 with those files
//!   ar-bench run DIR TARGET RUNS HLSJS play each file RUNS times (TARGET: alphareign or jellyfin)
//!   ar-bench report DIR                medians and worst cases from DIR/results.jsonl
//!   ar-bench down DIR                  stop both servers
//!
//! Nothing here touches real media: the files are test pictures made by ffmpeg.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

const PAGE: &str = include_str!("page.html");
const AR_PORT: u16 = 8383;
const JF_PORT: u16 = 8096;
const JF_NAME: &str = "ar-bench-jellyfin";
const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

/// The test files: name, audio made for it, container.
const FILES: &[(&str, &str, &str)] = &[
    ("Bench Remux (2026)", "aac", "mkv"),
    ("Bench Dts (2026)", "dts", "mkv"),
    ("Bench Direct (2026)", "aac", "mp4"),
    // Twenty minutes: long enough to show throttling and seeks beyond what is made.
    ("Bench Long (2026)", "aac", "mkv"),
];

/// Seconds of a test file.
fn seconds(name: &str) -> u32 {
    if name.contains("Long") { 1200 } else { 180 }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let dir = |i: usize| -> Result<PathBuf> {
        let d = PathBuf::from(args.get(i).ok_or_else(|| anyhow!("give the folder"))?);
        std::fs::create_dir_all(&d)?;
        Ok(std::fs::canonicalize(d)?)
    };
    match args.get(1).map(String::as_str) {
        Some("media") => media(&dir(2)?),
        Some("alphareign-up") => alphareign_up(&dir(2)?, Path::new(args.get(3).context("give the binary")?)).await,
        Some("jellyfin-up") => jellyfin_up(&dir(2)?).await,
        Some("run") => {
            let target = args.get(3).context("give the target")?.clone();
            let runs: usize = args.get(4).context("give the number of runs")?.parse()?;
            let hlsjs = std::fs::read_to_string(args.get(5).context("give the path of hls.min.js")?)?;
            run(&dir(2)?, &target, runs, hlsjs).await
        }
        Some("report") => report(&dir(2)?),
        Some("down") => down(&dir(2)?),
        _ => bail!("usage: ar-bench media|alphareign-up|jellyfin-up|run|report|down DIR ..."),
    }
}

fn ffmpeg(args: &[&str]) -> Result<()> {
    let status = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).status()?;
    if !status.success() {
        bail!("ffmpeg failed: {args:?}");
    }
    Ok(())
}

/// Three minutes of 1080p H.264 with keyframes where the picture changes (2 to 5 s apart), as a
/// film has, then muxed with each kind of sound.
fn media(dir: &Path) -> Result<()> {
    let movies = dir.join("media").join("Movies");
    std::fs::create_dir_all(&movies)?;
    for length in [180u32, 1200] {
        let video = dir.join(format!("video-{length}.mkv"));
        if video.exists() {
            continue;
        }
        let source = format!("testsrc2=size=1920x1080:rate=24000/1001:duration={length},noise=alls=10:allf=t");
        ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            &source,
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-b:v",
            "6M",
            "-maxrate",
            "9M",
            "-bufsize",
            "12M",
            "-bf",
            "3",
            "-x264-params",
            "keyint=120:min-keyint=24:scenecut=40",
            "-force_key_frames",
            "expr:gte(t,n_forced*3.3)",
            video.to_str().context("path")?,
        ])?;
    }
    for (name, audio, container) in FILES {
        let folder = movies.join(name);
        std::fs::create_dir_all(&folder)?;
        let out = folder.join(format!("{name}.{container}"));
        if out.exists() {
            continue;
        }
        let length = seconds(name);
        let video = dir.join(format!("video-{length}.mkv"));
        let tone = format!("sine=frequency=440:sample_rate=48000:duration={length}");
        let mut a: Vec<&str> = vec![
            "-i",
            video.to_str().context("path")?,
            "-f",
            "lavfi",
            "-i",
            &tone,
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:v",
            "copy",
        ];
        match *audio {
            "dts" => a.extend(["-af", "aformat=channel_layouts=5.1", "-c:a", "dca", "-strict", "-2", "-b:a", "1509k"]),
            _ => a.extend(["-c:a", "aac", "-b:a", "160k"]),
        }
        if *container == "mp4" {
            a.extend(["-movflags", "+faststart"]);
        }
        let out_s = out.to_str().context("path")?.to_string();
        a.push(&out_s);
        ffmpeg(&a)?;
        println!("made {}", out.display());
    }
    for length in [180u32, 1200] {
        std::fs::remove_file(dir.join(format!("video-{length}.mkv"))).ok();
    }
    Ok(())
}

fn files(dir: &Path) -> Vec<(String, PathBuf)> {
    FILES
        .iter()
        .map(|(name, _, container)| {
            (name.to_string(), dir.join("media").join("Movies").join(name).join(format!("{name}.{container}")))
        })
        .collect()
}

async fn wait_for(url: &str) -> Result<()> {
    let client = reqwest::Client::new();
    for _ in 0..240 {
        if client.get(url).send().await.is_ok_and(|r| r.status().is_success()) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("{url} did not answer")
}

async fn alphareign_up(dir: &Path, binary: &Path) -> Result<()> {
    let ar = dir.join("ar");
    std::fs::create_dir_all(&ar)?;
    let key = "benchbenchbenchbenchbenchbench01";
    let config = ar.join("alphareign.yaml");
    std::fs::write(
        &config,
        format!(
            "data_dir: {data}\nmedia_dir: {media}\nhost: 127.0.0.1\nport: {AR_PORT}\nlog_level: info\nadmin_username: bench\nadmin_password: bench-password-1\nsettings:\n  general.api_key: {key}\nlibraries:\n  - name: Movies\n    kind: movie\n",
            data = ar.join("data").display(),
            media = dir.join("media").display(),
        ),
    )?;
    let log = std::fs::File::create(ar.join("log.txt"))?;
    let child = Command::new(binary)
        .args(["--config", config.to_str().context("path")?])
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
        .context("start AlphaReign")?;
    std::fs::write(ar.join("pid"), child.id().to_string())?;
    let base = format!("http://127.0.0.1:{AR_PORT}");
    wait_for(&format!("{base}/api/v1/health")).await?;
    // The test files go straight into the catalogue: no metadata source is needed for them.
    let db = rusqlite::Connection::open(ar.join("data").join("alphareign.db"))?;
    db.busy_timeout(Duration::from_secs(10))?;
    let library: i64 = db.query_row("SELECT id FROM library WHERE folder = 'Movies'", [], |r| r.get(0))?;
    let now = 1_765_000_000i64;
    let client = reqwest::Client::new();
    let mut items = serde_json::Map::new();
    for (name, path) in files(dir) {
        let existing: Option<i64> = db
            .query_row("SELECT i.id FROM item i JOIN title t ON t.id = i.title_id WHERE t.name = ?1", [&name], |r| {
                r.get(0)
            })
            .ok();
        let item = match existing {
            Some(item) => item,
            None => {
                db.execute(
                    "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('movie', ?1, ?2, ?2, 2026, ?3)",
                    rusqlite::params![library, name, now],
                )?;
                let title = db.last_insert_rowid();
                db.execute(
                    "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (?1, 'movie', 'on_disk', ?2)",
                    rusqlite::params![title, now],
                )?;
                let item = db.last_insert_rowid();
                let relative = path.strip_prefix(dir.join("media").join("Movies"))?.to_string_lossy().into_owned();
                let size = std::fs::metadata(&path)?.len() as i64;
                db.execute(
                    "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![item, library, relative, size, now],
                )?;
                item
            }
        };
        let file: i64 = db.query_row("SELECT id FROM media_file WHERE item_id = ?1", [item], |r| r.get(0))?;
        let read: Value = client
            .post(format!("{base}/api/v1/play/files/{file}/facts"))
            .header("X-Api-Key", key)
            .send()
            .await?
            .json()
            .await?;
        println!("{name}: item {item}, file {file}, {read}");
        items.insert(name, json!(item));
    }
    std::fs::write(
        dir.join("alphareign.json"),
        serde_json::to_vec_pretty(&json!({"base": base, "auth": key, "items": items}))?,
    )?;
    Ok(())
}

const JF_CLIENT: &str = r#"MediaBrowser Client="ar-bench", Device="bench", DeviceId="setup", Version="1""#;

async fn jellyfin_up(dir: &Path) -> Result<()> {
    let jf = dir.join("jf");
    std::fs::create_dir_all(jf.join("config"))?;
    std::fs::create_dir_all(jf.join("cache"))?;
    let running = Command::new("docker").args(["ps", "-q", "-f", &format!("name={JF_NAME}")]).output()?;
    if running.stdout.is_empty() {
        let movies = dir.join("media").join("Movies");
        let status = Command::new("docker")
            .args(["run", "-d", "--name", JF_NAME, "-p", &format!("127.0.0.1:{JF_PORT}:8096")])
            .args(["-v", &format!("{}:/media/Movies:ro", movies.display())])
            .args(["-v", &format!("{}:/config", jf.join("config").display())])
            .args(["-v", &format!("{}:/cache", jf.join("cache").display())])
            .arg("jellyfin/jellyfin:latest")
            .status()?;
        if !status.success() {
            bail!("docker run failed");
        }
    }
    let base = format!("http://127.0.0.1:{JF_PORT}");
    wait_for(&format!("{base}/System/Info/Public")).await?;
    let client = reqwest::Client::new();
    let info: Value = client.get(format!("{base}/System/Info/Public")).send().await?.json().await?;
    if info["StartupWizardCompleted"] != json!(true) {
        let post = |path: &str, body: Value| {
            client.post(format!("{base}{path}")).header("Authorization", JF_CLIENT).json(&body).send()
        };
        post(
            "/Startup/Configuration",
            json!({"UICulture": "en-US", "MetadataCountryCode": "US", "PreferredMetadataLanguage": "en"}),
        )
        .await?;
        client.get(format!("{base}/Startup/User")).header("Authorization", JF_CLIENT).send().await?;
        post("/Startup/User", json!({"Name": "bench", "Password": "bench-password-1"})).await?;
        post("/Startup/RemoteAccess", json!({"EnableRemoteAccess": true, "EnableAutomaticPortMapping": false})).await?;
        post("/Startup/Complete", json!({})).await?;
    }
    let login: Value = client
        .post(format!("{base}/Users/AuthenticateByName"))
        .header("Authorization", JF_CLIENT)
        .json(&json!({"Username": "bench", "Pw": "bench-password-1"}))
        .send()
        .await?
        .json()
        .await?;
    let token = login["AccessToken"].as_str().context("no token")?.to_string();
    let user = login["User"]["Id"].as_str().context("no user")?.to_string();
    let auth = format!(r#"{JF_CLIENT}, Token="{token}""#);
    let folders: Value = client
        .get(format!("{base}/Library/VirtualFolders"))
        .header("Authorization", &auth)
        .send()
        .await?
        .json()
        .await?;
    if folders.as_array().is_none_or(|f| f.is_empty()) {
        client
            .post(format!("{base}/Library/VirtualFolders?name=Movies&collectionType=movies&refreshLibrary=true"))
            .header("Authorization", &auth)
            .json(
                &json!({"LibraryOptions": {"PathInfos": [{"Path": "/media/Movies"}], "EnableRealtimeMonitor": false}}),
            )
            .send()
            .await?;
    }
    let mut items = serde_json::Map::new();
    for attempt in 0..240 {
        // The first scan can run before the folder is seen; ask again now and then.
        if attempt % 15 == 5 {
            client.post(format!("{base}/Library/Refresh")).header("Authorization", &auth).send().await?;
        }
        let found: Value = client
            .get(format!("{base}/Items?Recursive=true&IncludeItemTypes=Movie&Fields=Path&UserId={user}"))
            .header("Authorization", &auth)
            .send()
            .await?
            .json()
            .await?;
        items.clear();
        for item in found["Items"].as_array().into_iter().flatten() {
            let path = item["Path"].as_str().unwrap_or_default();
            if let Some((name, _)) = files(dir).into_iter().find(|(name, _)| path.contains(name.as_str())) {
                items.insert(name, item["Id"].clone());
            }
        }
        if items.len() == FILES.len() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if items.len() != FILES.len() {
        bail!("Jellyfin found {} of {} files", items.len(), FILES.len());
    }
    println!("Jellyfin ready: {items:?}");
    std::fs::write(
        dir.join("jellyfin.json"),
        serde_json::to_vec_pretty(&json!({"base": base, "auth": token, "userId": user, "items": items}))?,
    )?;
    Ok(())
}

fn down(dir: &Path) -> Result<()> {
    let _ = Command::new("docker").args(["rm", "-f", JF_NAME]).status();
    if let Ok(pid) = std::fs::read_to_string(dir.join("ar").join("pid")) {
        let _ = Command::new("kill").arg(pid.trim()).status();
    }
    Ok(())
}

/// What a browser says it plays, in each server's own words: H.264 and AAC (stereo), MP4 files.
fn profiles() -> (Value, Value) {
    let ar = json!({
        "containers": ["mp4"],
        "video": [{"codec": "h264"}],
        "audio": [{"codec": "aac", "maxChannels": 2}, {"codec": "mp3", "maxChannels": 2}],
        "subtitles": {"text": ["webvtt"]}
    });
    let jf = json!({
        "MaxStreamingBitrate": 140000000, "MaxStaticBitrate": 140000000, "MusicStreamingTranscodingBitrate": 192000,
        "DirectPlayProfiles": [{"Container": "mp4,m4v", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac,mp3"}],
        "TranscodingProfiles": [{"Container": "mp4", "Type": "Video", "AudioCodec": "aac", "VideoCodec": "h264",
            "Context": "Streaming", "Protocol": "hls", "MaxAudioChannels": "2", "MinSegments": "1", "BreakOnNonKeyFrames": true}],
        "ContainerProfiles": [], "CodecProfiles": [],
        "SubtitleProfiles": [{"Format": "vtt", "Method": "External"}]
    });
    (ar, jf)
}

struct Shared {
    config: Mutex<Value>,
    result: Mutex<Option<Value>>,
    hlsjs: String,
    dir: PathBuf,
}

impl Shared {
    /// Bytes each server has written for streams so far.
    fn disk(&self) -> Value {
        json!({
            "alphareign": size(&self.dir.join("ar").join("data").join("cache").join("stream")),
            "jellyfin": size(&self.dir.join("jf").join("cache").join("transcodes")),
        })
    }
}

fn size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| size(&e.path())).sum()
}

async fn run(dir: &Path, target: &str, runs: usize, hlsjs: String) -> Result<()> {
    let server: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("{target}.json")))?)?;
    let shared =
        Arc::new(Shared { config: Mutex::new(Value::Null), result: Mutex::new(None), hlsjs, dir: dir.to_path_buf() });
    let app = {
        use axum::routing::{get, post};
        let s1 = shared.clone();
        let s2 = shared.clone();
        let s3 = shared.clone();
        let s4 = shared.clone();
        axum::Router::new()
            .route("/page", get(|| async { axum::response::Html(PAGE) }))
            .route("/hls.js", get(move || async move { ([("content-type", "text/javascript")], s1.hlsjs.clone()) }))
            .route("/config", get(move || async move { axum::Json(s2.config.lock().unwrap().clone()) }))
            .route("/mark", get(move || async move { axum::Json(s4.disk()) }))
            .route(
                "/result",
                post(move |axum::Json(v): axum::Json<Value>| async move {
                    *s3.result.lock().unwrap() = Some(v);
                }),
            )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let (ar_profile, jf_profile) = profiles();
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("results.jsonl"))?;
    for n in 0..runs {
        for (name, _) in files(dir) {
            let item = server["items"][&name].clone();
            *shared.config.lock().unwrap() = json!({
                "target": target, "file": name, "run": n,
                "base": server["base"], "auth": server["auth"], "userId": server["userId"],
                "itemId": item, "deviceId": format!("bench-{n}-{}", name.len()),
                "profile": ar_profile, "jellyfinProfile": jf_profile,
                "playSeconds": 4, "seeks": if seconds(&name) > 600 { json!([600, 120, 1100, 300]) } else { json!([90, 30, 150, 60]) }, "afterSeekSeconds": 3, "limitSeconds": 60,
            });
            *shared.result.lock().unwrap() = None;
            let profile_dir = dir.join(format!("chrome-{n}"));
            let mut chrome = Command::new(CHROME)
                .args(["--headless=new", "--disable-web-security", "--no-first-run", "--no-default-browser-check"])
                .args(["--autoplay-policy=no-user-gesture-required", "--use-mock-keychain", "--password-store=basic"])
                .arg(format!("--user-data-dir={}", profile_dir.display()))
                .arg(format!("http://127.0.0.1:{port}/page"))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("start Chrome")?;
            let mut result = None;
            for _ in 0..1200 {
                if let Some(r) = shared.result.lock().unwrap().take() {
                    result = Some(r);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let _ = chrome.kill();
            let _ = chrome.wait();
            let _ = std::fs::remove_dir_all(&profile_dir);
            let result = result
                .unwrap_or_else(|| json!({"target": target, "file": name, "run": n, "errors": ["no result in 120 s"]}));
            println!("{}", result);
            use std::io::Write;
            writeln!(out, "{}", result)?;
            // Let the server finish stopping the last stream.
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    Ok(())
}

fn median(mut v: Vec<f64>) -> (f64, f64, f64) {
    if v.is_empty() {
        return (f64::NAN, f64::NAN, f64::NAN);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    (v[v.len() / 2], v[0], v[v.len() - 1])
}

fn report(dir: &Path) -> Result<()> {
    let text = std::fs::read_to_string(dir.join("results.jsonl"))?;
    let mut groups: BTreeMap<(String, String), Vec<Value>> = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line)?;
        let key = (v["file"].as_str().unwrap_or("?").to_string(), v["target"].as_str().unwrap_or("?").to_string());
        groups.entry(key).or_default().push(v);
    }
    println!(
        "| File | Server | Method | Runs | First picture ms (median, min-max) | Seek to picture ms (median, max) | Seek to playing ms (median, max) | Written after 4 s, MB | Stalls | Errors |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for ((file, target), runs) in groups {
        let num = |v: &Value| v.as_f64();
        let first = median(runs.iter().filter_map(|r| num(&r["firstFrameMs"])).collect());
        let seeks: Vec<&Value> = runs.iter().flat_map(|r| r["seeks"].as_array().into_iter().flatten()).collect();
        let frame = median(seeks.iter().filter_map(|s| num(&s["frameMs"])).collect());
        let playing = median(seeks.iter().filter_map(|s| num(&s["playingMs"])).collect());
        let stalls: f64 = runs.iter().filter_map(|r| num(&r["stalls"])).sum();
        let errors: usize = runs.iter().map(|r| r["errors"].as_array().map_or(0, |e| e.len())).sum();
        let method = runs.iter().find_map(|r| r["method"].as_str()).unwrap_or("?");
        let disk = median(runs.iter().filter_map(|r| num(&r["disk"][target.as_str()])).map(|b| b / 1e6).collect());
        println!(
            "| {file} | {target} | {method} | {} | {:.0} ({:.0}-{:.0}) | {:.0} ({:.0}) | {:.0} ({:.0}) | {:.0} | {stalls} | {errors} |",
            runs.len(),
            first.0,
            first.1,
            first.2,
            frame.0,
            frame.2,
            playing.0,
            playing.2,
            disk.0
        );
    }
    Ok(())
}
