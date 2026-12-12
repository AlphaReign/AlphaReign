//! ar-bench: measures streaming on this machine, AlphaReign against Jellyfin, with the same
//! generated files and the same browser player.
//!
//!   ar-bench media DIR                 make the test files in DIR/media/Movies
//!   ar-bench alphareign-up DIR BINARY  start AlphaReign on port 8383 with those files
//!   ar-bench jellyfin-up DIR           start Jellyfin in Docker on port 8096 with those files
//!   ar-bench run DIR TARGET RUNS HLSJS play each file RUNS times (TARGET: alphareign or jellyfin)
//!   ar-bench report DIR                medians and worst cases from DIR/results.jsonl
//!   ar-bench down DIR                  stop both servers
//!   ar-bench shots DIR BASE USER PASSWORD PATH...  screenshots of pages of the web app, signed in
//!
//! Nothing here touches real media: the files are test pictures made by ffmpeg.

mod shots;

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
pub(crate) const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

/// The test files: name, audio made for it, container.
const FILES: &[(&str, &str, &str)] = &[
    ("Bench Remux (2026)", "aac", "mkv"),
    ("Bench Dts (2026)", "dts", "mkv"),
    ("Bench Direct (2026)", "aac", "mp4"),
    // Twenty minutes: long enough to show throttling and seeks beyond what is made.
    ("Bench Long (2026)", "aac", "mkv"),
    // HEVC 10-bit HDR10: a browser that asks for H.264 makes both servers convert it and tone-map.
    ("Bench Hdr (2026)", "aac", "mkv"),
    // The same in 4K (two minutes), for how many 4K conversions a machine holds.
    ("Bench Hdr4k (2026)", "aac", "mkv"),
];

/// Seconds of a test file.
fn seconds(name: &str) -> u32 {
    if name.contains("Long") {
        1200
    } else if name.contains("4k") {
        120
    } else {
        180
    }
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
        Some("alphareign-docker-up") => {
            alphareign_docker_up(&dir(2)?, args.get(3).map_or("alphareign:streaming", String::as_str)).await
        }
        Some("jellyfin-up") => jellyfin_up(&dir(2)?).await,
        Some("run") => {
            let target = args.get(3).context("give the target")?.clone();
            let runs: usize = args.get(4).context("give the number of runs")?.parse()?;
            let hlsjs = std::fs::read_to_string(args.get(5).context("give the path of hls.min.js")?)?;
            run(&dir(2)?, &target, runs, hlsjs).await
        }
        Some("report") => report(&dir(2)?),
        Some("try") => try_it(&dir(2)?, Path::new(args.get(3).context("give the binary")?)).await,
        Some("fragments") => fragments(&args[2..]).await,
        Some("shots") => {
            let arg = |n: usize| args.get(n).cloned().context("ar-bench shots DIR BASE USER PASSWORD PATH...");
            shots::shots(&dir(2)?, &arg(3)?, &arg(4)?, &arg(5)?, &args[6.min(args.len())..]).await
        }
        Some("load") => {
            let target = args.get(3).context("give the target")?.clone();
            let file = args.get(4).context("give the file name")?.clone();
            let viewers: usize = args.get(5).context("give the number of viewers")?.parse()?;
            let seconds: f64 = args.get(6).map_or(Ok(60.0), |s| s.parse())?;
            load(&dir(2)?, &target, &file, viewers, seconds).await
        }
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
    for (file, size, length, rate) in
        [("video-hdr.mkv", "1920x1080", 180, "8M"), ("video-hdr4k.mkv", "3840x2160", 120, "20M")]
    {
        let hdr = dir.join(file);
        if hdr.exists() {
            continue;
        }
        let hdr_source =
            format!("testsrc2=size={size}:rate=24000/1001:duration={length},noise=alls=10:allf=t,format=yuv420p10le");
        {
            ffmpeg(&[
                "-f",
                "lavfi",
                "-i",
                &hdr_source,
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-b:v",
                rate,
                "-x265-params",
                "log-level=error:keyint=96:hdr10=1:repeat-headers=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "smpte2084",
                "-colorspace",
                "bt2020nc",
                hdr.to_str().context("path")?,
            ])?;
        }
    }
    for (name, audio, container) in FILES {
        let folder = movies.join(name);
        std::fs::create_dir_all(&folder)?;
        let out = folder.join(format!("{name}.{container}"));
        if out.exists() {
            continue;
        }
        let length = seconds(name);
        let video = if name.contains("4k") {
            dir.join("video-hdr4k.mkv")
        } else if name.contains("Hdr") {
            dir.join("video-hdr.mkv")
        } else {
            dir.join(format!("video-{length}.mkv"))
        };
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
    std::fs::remove_file(dir.join("video-hdr.mkv")).ok();
    std::fs::remove_file(dir.join("video-hdr4k.mkv")).ok();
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

const AR_KEY: &str = "benchbenchbenchbenchbenchbench01";
const AR_DOCKER_PORT: u16 = 8384;
const AR_DOCKER_NAME: &str = "ar-bench-alphareign";

async fn alphareign_up(dir: &Path, binary: &Path) -> Result<()> {
    let ar = dir.join("ar");
    std::fs::create_dir_all(&ar)?;
    let config = ar.join("alphareign.yaml");
    std::fs::write(
        &config,
        format!(
            "data_dir: {data}\nmedia_dir: {media}\nhost: 127.0.0.1\nport: {AR_PORT}\nlog_level: info\nadmin_username: bench\nadmin_password: bench-password-1\nsettings:\n  general.api_key: {AR_KEY}\n  streaming.enabled: true\nlibraries:\n  - name: Movies\n    kind: movie\n",
            data = ar.join("data").display(),
            media = dir.join("media").display(),
        ),
    )?;
    let start = || -> Result<()> {
        let log = std::fs::File::create(ar.join("log.txt"))?;
        let child = Command::new(binary)
            .args(["--config", config.to_str().context("path")?])
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .context("start AlphaReign")?;
        std::fs::write(ar.join("pid"), child.id().to_string())?;
        Ok(())
    };
    let stop = || {
        if let Ok(pid) = std::fs::read_to_string(ar.join("pid")) {
            let _ = Command::new("kill").arg(pid.trim()).status();
        }
    };
    let base = format!("http://127.0.0.1:{AR_PORT}");
    register(dir, &ar.join("data"), &base, "alphareign", start, stop).await
}

/// The same program in the Docker image, with the same files: like for like with Jellyfin.
async fn alphareign_docker_up(dir: &Path, image: &str) -> Result<()> {
    let ard = dir.join("ard");
    std::fs::create_dir_all(ard.join("data"))?;
    let config = ard.join("alphareign.yaml");
    std::fs::write(&config, "libraries:\n  - name: Movies\n    kind: movie\n")?;
    let uid = String::from_utf8(Command::new("id").arg("-u").output()?.stdout)?.trim().to_string();
    let gid = String::from_utf8(Command::new("id").arg("-g").output()?.stdout)?.trim().to_string();
    let start = || -> Result<()> {
        let status = Command::new("docker")
            .args(["run", "-d", "--name", AR_DOCKER_NAME, "-p", &format!("127.0.0.1:{AR_DOCKER_PORT}:8282")])
            .args(["--user", &format!("{uid}:{gid}")])
            .args(["-v", &format!("{}:/data", ard.join("data").display())])
            .args(["-v", &format!("{}:/media", dir.join("media").display())])
            .args(["-v", &format!("{}:/config.yaml:ro", config.display())])
            .args([
                "-e",
                "AR_CONFIG=/config.yaml",
                "-e",
                "AR_ADMIN_USERNAME=bench",
                "-e",
                "AR_ADMIN_PASSWORD=bench-password-1",
            ])
            .args(["-e", &format!("AR_GENERAL_API_KEY={AR_KEY}"), "-e", "AR_STREAMING_ENABLED=true"])
            .arg(image)
            .stdout(Stdio::null())
            .status()?;
        if !status.success() {
            bail!("docker run failed");
        }
        Ok(())
    };
    let stop = || {
        let _ = Command::new("docker").args(["rm", "-f", AR_DOCKER_NAME]).stdout(Stdio::null()).status();
    };
    stop();
    let base = format!("http://127.0.0.1:{AR_DOCKER_PORT}");
    register(dir, &ard.join("data"), &base, "alphareign-docker", start, stop).await
}

/// Start the server so it makes its database, stop it, put the test files in the catalogue (no
/// metadata source is needed for them), start it again, and have it read the files.
async fn register(
    dir: &Path,
    data: &Path,
    base: &str,
    name: &str,
    start: impl Fn() -> Result<()>,
    stop: impl Fn(),
) -> Result<()> {
    start()?;
    wait_for(&format!("{base}/api/v1/health")).await?;
    stop();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut ids = Vec::new();
    {
        let db = rusqlite::Connection::open(data.join("alphareign.db"))?;
        db.busy_timeout(Duration::from_secs(10))?;
        let library: i64 = db.query_row("SELECT id FROM library WHERE folder = 'Movies'", [], |r| r.get(0))?;
        let now = 1_765_000_000i64;
        for (title, path) in files(dir) {
            let existing: Option<i64> = db
                .query_row(
                    "SELECT i.id FROM item i JOIN title t ON t.id = i.title_id WHERE t.name = ?1",
                    [&title],
                    |r| r.get(0),
                )
                .ok();
            let item = match existing {
                Some(item) => item,
                None => {
                    db.execute(
                        "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('movie', ?1, ?2, ?2, 2026, ?3)",
                        rusqlite::params![library, title, now],
                    )?;
                    let t = db.last_insert_rowid();
                    db.execute(
                        "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (?1, 'movie', 'on_disk', ?2)",
                        rusqlite::params![t, now],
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
            ids.push((title, item, file));
        }
    }
    start()?;
    wait_for(&format!("{base}/api/v1/health")).await?;
    let client = reqwest::Client::new();
    let mut items = serde_json::Map::new();
    for (title, item, file) in ids {
        let read: Value = client
            .post(format!("{base}/api/v1/play/files/{file}/facts"))
            .header("X-Api-Key", AR_KEY)
            .send()
            .await?
            .json()
            .await?;
        println!("{title}: item {item}, file {file}, {read}");
        items.insert(title, json!(item));
    }
    std::fs::write(
        dir.join(format!("{name}.json")),
        serde_json::to_vec_pretty(&json!({"base": base, "auth": AR_KEY, "items": items}))?,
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
    // Tone mapping is off in Jellyfin by default; on, its pictures are right, as ours are.
    let mut encoding: Value = client
        .get(format!("{base}/System/Configuration/encoding"))
        .header("Authorization", &auth)
        .send()
        .await?
        .json()
        .await?;
    encoding["EnableTonemapping"] = json!(true);
    client
        .post(format!("{base}/System/Configuration/encoding"))
        .header("Authorization", &auth)
        .json(&encoding)
        .send()
        .await?;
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
    let _ = Command::new("docker").args(["rm", "-f", JF_NAME, AR_DOCKER_NAME]).status();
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
            "alphareign-docker": size(&self.dir.join("ard").join("data").join("cache").join("stream")),
            "cpu": docker_cpu(),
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
    // BENCH_FILES picks files by part of their name; BENCH_MAX_BITRATE (bits a second) makes both
    // servers convert, by the limit a remote viewer would have.
    let only = std::env::var("BENCH_FILES").unwrap_or_default().to_lowercase();
    let max_bitrate: u64 = std::env::var("BENCH_MAX_BITRATE").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut ar_profile = ar_profile;
    let mut jf_profile = jf_profile;
    if max_bitrate > 0 {
        ar_profile["maxBitrate"] = json!(max_bitrate);
        jf_profile["MaxStreamingBitrate"] = json!(max_bitrate);
    }
    for n in 0..runs {
        for (name, _) in files(dir) {
            if !only.is_empty() && !only.split(',').any(|o| name.to_lowercase().contains(o)) {
                continue;
            }
            let item = server["items"][&name].clone();
            *shared.config.lock().unwrap() = json!({
                "target": target, "file": name, "run": n,
                "base": server["base"], "auth": server["auth"], "userId": server["userId"],
                "itemId": item, "deviceId": format!("bench-{n}-{}", name.len()),
                "profile": ar_profile, "jellyfinProfile": jf_profile, "maxBitrate": if max_bitrate > 0 { max_bitrate } else { 140_000_000 },
                "playSeconds": 4, "seeks": if seconds(&name) > 600 { json!([600, 120, 1100, 300]) } else { json!([90, 30, 150, 60]) }, "afterSeekSeconds": 3, "limitSeconds": 120,
            });
            *shared.result.lock().unwrap() = None;
            // Every run starts cold: nothing kept from the run before (Jellyfin also ends empty).
            for cache in [
                dir.join("ar").join("data").join("cache").join("stream"),
                dir.join("ard").join("data").join("cache").join("stream"),
            ] {
                let _ = std::fs::remove_dir_all(&cache);
            }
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
        "| File | Server | Method | Runs | First picture ms (median, min-max) | Seek to picture ms (median, max) | Seek to playing ms (median, max) | Written after 4 s, MB | CPU at 4 s, % of a core | Stalls | Errors |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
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
        let cpu = median(runs.iter().filter_map(|r| num(&r["disk"]["cpu"][target.as_str()])).collect());
        println!(
            "| {file} | {target} | {method} | {} | {:.0} ({:.0}-{:.0}) | {:.0} ({:.0}) | {:.0} ({:.0}) | {:.0} | {:.0} | {stalls} | {errors} |",
            runs.len(),
            first.0,
            first.1,
            first.2,
            frame.0,
            frame.2,
            playing.0,
            playing.2,
            disk.0,
            cpu.0
        );
    }
    Ok(())
}

/// Processor use of each server container now, in percent of one core.
fn docker_cpu() -> Value {
    let out = Command::new("docker")
        .args(["stats", "--no-stream", "--format", "{{.Name}} {{.CPUPerc}}", JF_NAME, AR_DOCKER_NAME])
        .stderr(Stdio::null())
        .output();
    let mut map = serde_json::Map::new();
    if let Ok(out) = out {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((name, cpu)) = line.split_once(' ') {
                let target = if name == JF_NAME { "jellyfin" } else { "alphareign-docker" };
                map.insert(target.into(), json!(cpu.trim_end_matches('%').parse::<f64>().unwrap_or(0.0)));
            }
        }
    }
    Value::Object(map)
}

/// Run ffmpeg with these arguments (writing fragmented MP4 to stdout) and print when each
/// fragment comes out of the pipe: to see delays between the encoder and the reader.
async fn fragments(args: &[String]) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let started = std::time::Instant::now();
    let mut child = tokio::process::Command::new("ffmpeg")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let mut out = child.stdout.take().context("no stdout")?;
    let mut window: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut seen = 0;
    loop {
        let n = out.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        window.extend_from_slice(&buf[..n]);
        let mut at = 0;
        while let Some(pos) = window[at..].windows(4).position(|w| w == b"moof") {
            seen += 1;
            println!("fragment {seen} at {} ms", started.elapsed().as_millis());
            at += pos + 4;
        }
        let keep = window.len().saturating_sub(3);
        window.drain(..keep.max(at).min(window.len()));
    }
    println!("end at {} ms", started.elapsed().as_millis());
    let _ = child.wait().await;
    Ok(())
}

/// An address relative to a playlist's address.
fn join_url(base: &str, relative: &str) -> String {
    if relative.starts_with("http://") || relative.starts_with("https://") {
        return relative.to_string();
    }
    let origin_end =
        base.find("://").map(|i| i + 3).and_then(|i| base[i..].find('/').map(|j| i + j)).unwrap_or(base.len());
    if relative.starts_with('/') {
        return format!("{}{relative}", &base[..origin_end]);
    }
    let path = base[origin_end..].split('?').next().unwrap_or("");
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    let (rel_path, query) = match relative.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (relative, None),
    };
    for piece in rel_path.split('/') {
        match piece {
            ".." => {
                parts.pop();
            }
            "." => {}
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    match query {
        Some(q) => format!("{}{joined}?{q}", &base[..origin_end]),
        None => format!("{}{joined}", &base[..origin_end]),
    }
}

/// A media playlist: the init segment and each segment with its length.
async fn media_playlist(client: &reqwest::Client, url: &str) -> Result<(Option<String>, Vec<(String, f64)>)> {
    let text = client.get(url).send().await?.text().await?;
    let mut init = None;
    let mut segments = Vec::new();
    let mut duration = 0.0;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            init = rest.split('"').next().map(|u| join_url(url, u));
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            duration = rest.trim_end_matches(',').split(',').next().unwrap_or("0").parse().unwrap_or(0.0);
        } else if !line.starts_with('#') && !line.trim().is_empty() {
            segments.push((join_url(url, line.trim()), duration));
        }
    }
    Ok((init, segments))
}

/// One viewer: starts a session, then fetches segments as a player does (up to 30 s ahead of
/// what plays), and counts a stall each time a segment comes later than it is needed.
async fn viewer(server: &Value, target: &str, item: &Value, n: usize, seconds: f64) -> Result<Value> {
    let client = reqwest::Client::new();
    let base = server["base"].as_str().context("base")?.to_string();
    let auth = server["auth"].as_str().context("auth")?.to_string();
    let (mut ar_profile, mut jf_profile) = profiles();
    // Each viewer a slightly different limit: their own stream, as different people would have,
    // not one stream shared by all.
    let limit = 8_000_000u64 - n as u64 * 100_000;
    ar_profile["maxBitrate"] = json!(limit);
    jf_profile["MaxStreamingBitrate"] = json!(limit);
    let started = std::time::Instant::now();
    let mut got = json!({});
    let (master, stop): (String, Box<dyn Fn() -> reqwest::RequestBuilder + Send>) = if target.starts_with("alphareign")
    {
        let r: Value = client
            .post(format!("{base}/api/v1/play/sessions"))
            .header("X-Api-Key", &auth)
            .json(&json!({"itemId": item, "start": 0, "profile": ar_profile}))
            .send()
            .await?
            .json()
            .await?;
        let hls = r["urls"]["hls"].as_str().with_context(|| format!("no stream: {r}"))?.to_string();
        got = json!({"method": r["method"], "height": r["video"]["height"], "reasons": r["reasons"]});
        let id = r["sessionId"].as_str().unwrap_or_default().to_string();
        let (c, b, a) = (client.clone(), base.clone(), auth.clone());
        (
            format!("{base}{hls}"),
            Box::new(move || c.delete(format!("{b}/api/v1/play/sessions/{id}")).header("X-Api-Key", a.clone())),
        )
    } else {
        let device = format!("load-{n}-{}", std::process::id());
        let header = format!(
            r#"MediaBrowser Client="ar-bench", Device="load", DeviceId="{device}", Version="1", Token="{auth}""#
        );
        let user = server["userId"].as_str().unwrap_or_default();
        let r: Value = client
            .post(format!(
                "{base}/Items/{}/PlaybackInfo?UserId={user}&IsPlayback=true&AutoOpenLiveStream=true",
                item.as_str().unwrap_or_default()
            ))
            .header("Authorization", &header)
            .json(&json!({"DeviceProfile": jf_profile}))
            .send()
            .await?
            .json()
            .await?;
        let url = r["MediaSources"][0]["TranscodingUrl"].as_str().context("no transcoding url")?.to_string();
        got = json!({"reasons": url.split("TranscodeReasons=").nth(1).and_then(|s| s.split('&').next())});
        let session = r["PlaySessionId"].as_str().unwrap_or_default().to_string();
        let (c, b) = (client.clone(), base.clone());
        (
            format!("{base}{url}"),
            Box::new(move || {
                c.delete(format!("{b}/Videos/ActiveEncodings?deviceId={device}&playSessionId={session}"))
                    .header("Authorization", header.clone())
            }),
        )
    };
    // Whatever happens while playing, the session is ended: a viewer that fails must not hold
    // the server's room.
    let outcome = play(&client, &master, seconds, started).await;
    let _ = stop().send().await;
    let mut result = outcome?;
    result["viewer"] = json!(n);
    result["got"] = got;
    Ok(result)
}

/// Fetch a stream as a player does, from its master playlist.
async fn play(client: &reqwest::Client, master: &str, seconds: f64, started: std::time::Instant) -> Result<Value> {
    // The master playlist: the video playlist, and an audio playlist when sound is separate.
    let text = client.get(master).send().await?.text().await?;
    let video_url = text
        .lines()
        .find(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| join_url(master, l.trim()))
        .context("no variant")?;
    let audio_url = text
        .lines()
        .find(|l| l.starts_with("#EXT-X-MEDIA:TYPE=AUDIO") && l.contains("DEFAULT=YES"))
        .and_then(|l| l.split("URI=\"").nth(1))
        .and_then(|u| u.split('"').next())
        .map(|u| join_url(master, u));
    let (video_init, video) = media_playlist(client, &video_url).await?;
    let audio = match &audio_url {
        Some(u) => Some(media_playlist(client, u).await?),
        None => None,
    };
    let get = |url: String| {
        let c = client.clone();
        async move { c.get(url).send().await?.error_for_status()?.bytes().await.map(|b| b.len()) }
    };
    if let Some(init) = video_init {
        get(init).await?;
    }
    if let Some((Some(init), _)) = &audio {
        get(init.clone()).await?;
    }
    let mut first_ms = None;
    let mut play_start: Option<std::time::Instant> = None;
    let mut stall = Duration::ZERO;
    let mut stalls = 0;
    let mut due = 0.0;
    for (i, (url, length)) in video.iter().enumerate() {
        if due >= seconds {
            break;
        }
        // Keep at most 30 s ahead of what plays.
        if let Some(t0) = play_start {
            let playing = t0.elapsed().as_secs_f64() - stall.as_secs_f64();
            if due - playing > 30.0 {
                tokio::time::sleep(Duration::from_secs_f64(due - playing - 30.0)).await;
            }
        }
        let video_part = get(url.clone());
        let audio_part = audio.as_ref().and_then(|(_, list)| list.get(i)).map(|(u, _)| get(u.clone()));
        video_part.await?;
        if let Some(a) = audio_part {
            a.await?;
        }
        match play_start {
            None => {
                first_ms = Some(started.elapsed().as_millis() as u64);
                play_start = Some(std::time::Instant::now());
            }
            Some(t0) => {
                // This segment was needed when playback reached `due`.
                let playing = t0.elapsed().as_secs_f64() - stall.as_secs_f64();
                if playing > due {
                    stalls += 1;
                    stall += Duration::from_secs_f64(playing - due);
                }
            }
        }
        due += length;
    }
    // When the last segment came: with the first, how fast the stream was made under load.
    let end_ms = started.elapsed().as_millis() as u64;
    Ok(
        json!({"firstMs": first_ms, "endMs": end_ms, "stalls": stalls, "stallMs": stall.as_millis() as u64, "played": due}),
    )
}

/// `viewers` people start the same file at once and watch `seconds` of it.
async fn load(dir: &Path, target: &str, file: &str, viewers: usize, seconds: f64) -> Result<()> {
    let server: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("{target}.json")))?)?;
    let name =
        FILES.iter().map(|f| f.0).find(|n| n.to_lowercase().contains(&file.to_lowercase())).context("no such file")?;
    let item = server["items"][name].clone();
    for cache in [
        dir.join("ar").join("data").join("cache").join("stream"),
        dir.join("ard").join("data").join("cache").join("stream"),
    ] {
        let _ = std::fs::remove_dir_all(&cache);
    }
    let mut tasks = Vec::new();
    for n in 0..viewers {
        let (server, target, item) = (server.clone(), target.to_string(), item.clone());
        tasks.push(tokio::spawn(async move { viewer(&server, &target, &item, n, seconds).await }));
    }
    // Half way through, what the server says about each stream (AlphaReign only): how far ahead of
    // its viewer it is ready, how far it raced, how many runs work.
    let sample = {
        let (server, target) = (server.clone(), target.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs_f64(seconds / 2.0)).await;
            if !target.starts_with("alphareign") {
                return Value::Null;
            }
            let url = format!("{}/api/v1/play/sessions", server["base"].as_str().unwrap_or_default());
            let r = reqwest::Client::new()
                .get(url)
                .header("X-Api-Key", server["auth"].as_str().unwrap_or_default())
                .send()
                .await;
            match r {
                Ok(r) => r
                    .json::<Value>()
                    .await
                    .map(|v| {
                        json!(
                            v["sessions"]
                                .as_array()
                                .map(|s| s.iter().map(|x| x["counters"].clone()).collect::<Vec<_>>())
                        )
                    })
                    .unwrap_or(Value::Null),
                Err(_) => Value::Null,
            }
        })
    };
    let mut results = Vec::new();
    for t in tasks {
        results.push(match t.await? {
            Ok(v) => v,
            Err(e) => json!({"error": e.to_string()}),
        });
    }
    // A viewer the server turned away for load is counted apart from one whose stream failed.
    let stalled = results.iter().filter(|r| r["stalls"].as_u64().unwrap_or(0) > 0).count();
    let busy = |r: &&Value| r["error"].as_str().map(|e| e.contains("server_busy"));
    let refused = results.iter().filter(|r| busy(r) == Some(true)).count();
    let failed = results.iter().filter(|r| busy(r) == Some(false)).count();
    let stall_ms: u64 = results.iter().filter_map(|r| r["stallMs"].as_u64()).sum();
    let sample = sample.await.unwrap_or(Value::Null);
    let line = json!({"target": target, "file": name, "viewers": viewers, "stalledViewers": stalled, "refused": refused, "failed": failed, "stallMs": stall_ms, "results": results, "sample": sample});
    println!("{line}");
    use std::io::Write;
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("load.jsonl"))?;
    writeln!(out, "{line}")?;
    Ok(())
}

const TRY_PORT: u16 = 8390;

/// For trying the player by hand: a movie (H.264, DTS 5.1, styled ASS subtitles) and two HDR
/// episodes of a series, a server on port 8390 with its own data folder and watching switched on.
/// Runs until Ctrl-C, then stops the server. Nothing here is real media.
async fn try_it(dir: &Path, binary: &Path) -> Result<()> {
    let media = dir.join("media");
    let movie = media.join("Movies").join("Try Movie (2026)");
    let season = media.join("Series").join("Try Series").join("Season 01");
    std::fs::create_dir_all(&movie)?;
    std::fs::create_dir_all(&season)?;
    let ass = dir.join("try.ass");
    std::fs::write(
        &ass,
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,64,&H0000FFFF,&H000000FF,&H00000000,&H64000000,-1,0,0,0,100,100,0,0,1,4,2,2,40,40,60,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:02.00,0:00:08.00,Default,,0,0,0,,{\\an8}Styled subtitles, drawn by the page\nDialogue: 0,0:00:10.00,0:00:20.00,Default,,0,0,0,,{\\c&H00FF00&}Green, then {\\c&HFF00FF&}pink\n",
    )?;
    let movie_file = movie.join("Try Movie (2026).mkv");
    if !movie_file.exists() {
        ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=24000/1001:duration=60",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:sample_rate=48000:duration=60",
            "-i",
            ass.to_str().context("path")?,
            "-map",
            "0",
            "-map",
            "1",
            "-map",
            "2",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-b:v",
            "5M",
            "-g",
            "72",
            "-af",
            "aformat=channel_layouts=5.1",
            "-c:a",
            "dca",
            "-strict",
            "-2",
            "-b:a",
            "1509k",
            "-c:s",
            "ass",
            "-metadata:s:a:0",
            "language=eng",
            "-metadata:s:s:0",
            "language=eng",
            movie_file.to_str().context("path")?,
        ])?;
    }
    for episode in [1, 2] {
        let file = season.join(format!("Try Series - S01E0{episode}.mkv"));
        if file.exists() {
            continue;
        }
        let source = format!(
            "testsrc2=size=1920x1080:rate=24000/1001:duration=60,hue=h={}:s=1,format=yuv420p10le",
            episode * 90
        );
        ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            &source,
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=550:sample_rate=48000:duration=60",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-b:v",
            "6M",
            "-x265-params",
            "log-level=error:keyint=72:hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc",
            "-color_primaries",
            "bt2020",
            "-color_trc",
            "smpte2084",
            "-colorspace",
            "bt2020nc",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            file.to_str().context("path")?,
        ])?;
    }
    let data = dir.join("data");
    let config = dir.join("alphareign.yaml");
    std::fs::write(
        &config,
        format!(
            "data_dir: {}\nmedia_dir: {}\nhost: 127.0.0.1\nport: {TRY_PORT}\nadmin_username: admin\nadmin_password: try-the-player\nsettings:\n  streaming.enabled: true\nlibraries:\n  - name: Movies\n    kind: movie\n  - name: Series\n    kind: series\n",
            data.display(),
            media.display()
        ),
    )?;
    let start = || {
        Command::new(binary)
            .args(["--config", config.to_str().unwrap_or_default()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    let base = format!("http://127.0.0.1:{TRY_PORT}");
    // First start makes the database; the files then go into the catalogue directly.
    let mut server = start().context("start AlphaReign")?;
    wait_for(&format!("{base}/api/v1/health")).await?;
    let _ = server.kill();
    let _ = server.wait();
    {
        let db = rusqlite::Connection::open(data.join("alphareign.db"))?;
        db.busy_timeout(Duration::from_secs(10))?;
        let library = |folder: &str| -> Result<i64> {
            Ok(db.query_row("SELECT id FROM library WHERE folder = ?1", [folder], |r| r.get(0))?)
        };
        let (movies, series) = (library("Movies")?, library("Series")?);
        let now = 1_765_000_000i64;
        let have: i64 = db.query_row("SELECT count(*) FROM title", [], |r| r.get(0))?;
        if have == 0 {
            let add_file = |item: i64, library: i64, path: &Path, root: &str| -> Result<()> {
                let relative = path.strip_prefix(media.join(root))?.to_string_lossy().into_owned();
                let size = std::fs::metadata(path)?.len() as i64;
                db.execute(
                    "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![item, library, relative, size, now],
                )?;
                Ok(())
            };
            db.execute("INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('movie', ?1, 'Try Movie', 'Try Movie', 2026, ?2)", rusqlite::params![movies, now])?;
            let t = db.last_insert_rowid();
            db.execute(
                "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (?1, 'movie', 'on_disk', ?2)",
                rusqlite::params![t, now],
            )?;
            add_file(db.last_insert_rowid(), movies, &movie_file, "Movies")?;
            db.execute("INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Try Series', 'Try Series', 2026, ?2)", rusqlite::params![series, now])?;
            let t = db.last_insert_rowid();
            for episode in [1, 2] {
                db.execute(
                    "INSERT INTO item (title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at) VALUES (?1, 'episode', 1, ?2, ?3, '2026-01-01', 'on_disk', ?4)",
                    rusqlite::params![t, episode, format!("Episode {episode}"), now],
                )?;
                add_file(
                    db.last_insert_rowid(),
                    series,
                    &season.join(format!("Try Series - S01E0{episode}.mkv")),
                    "Series",
                )?;
            }
        }
    }
    let mut server = start().context("start AlphaReign")?;
    wait_for(&format!("{base}/api/v1/health")).await?;
    println!(
        "\nAlphaReign (branch streaming) is at {base}\nSign in as admin with the password try-the-player.\nThe movie is under Library; the series has two episodes (Up next).\nPress Ctrl-C to stop it. Its data stays in {}.\n",
        dir.display()
    );
    tokio::signal::ctrl_c().await?;
    let _ = server.kill();
    let _ = server.wait();
    println!("Stopped.");
    Ok(())
}
