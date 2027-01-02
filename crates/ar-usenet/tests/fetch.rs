//! Downloading posts from fake news servers.

use std::sync::atomic::{AtomicU64, Ordering};

use ar_usenet::fake::{FakeServer, nzb_document};
use ar_usenet::fetch::fetch;
use ar_usenet::nntp::{self, NntpError, Server};
use ar_usenet::{UsenetError, nzb};
use tokio::sync::watch;

fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(97).wrapping_add(seed).wrapping_add((i / 251) as u8)).collect()
}

fn server(addr: std::net::SocketAddr, priority: i64) -> Server {
    Server {
        id: priority + 1,
        name: format!("fake{priority}"),
        host: addr.ip().to_string(),
        port: addr.port(),
        tls: false,
        username: String::new(),
        password: String::new(),
        connections: 4,
        priority,
    }
}

fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "alphareign-fetch-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_of_several_files_arrives_intact() {
    let mut fake = FakeServer::default();
    let a = fake.post("movie.part1.rar", &data(250_000, 1), 30_000);
    let b = fake.post("movie.part2.rar", &data(101_234, 2), 30_000);
    let c = fake.post("tiny.nfo", &data(10, 3), 30_000);
    let (fake, addr) = fake.start().await;
    let nzb = nzb::parse(&nzb_document(&[&a.nzb_entry, &b.nzb_entry, &c.nzb_entry], None)).unwrap();

    let dir = folder("intact");
    let progress = AtomicU64::new(0);
    let (_stop, cancel) = watch::channel(false);
    let report = fetch(&nzb.files, &[server(addr, 0)], &dir, &progress, cancel).await.unwrap();

    assert!(report.is_complete(), "{report:?}");
    for posted in [&a, &b, &c] {
        assert_eq!(std::fs::read(dir.join(&posted.name)).unwrap(), posted.data, "{}", posted.name);
    }
    assert_eq!(report.total_articles(), 9 + 4 + 1);
    assert_eq!(fake.bodies_served.load(Ordering::SeqCst), 14);
    assert!(fake.connections_opened.load(Ordering::SeqCst) <= 4, "no more connections than the server allows");
    assert!(progress.load(Ordering::SeqCst) >= 351_244);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_server_fills_in_what_the_first_one_lacks() {
    let mut primary = FakeServer::default();
    let mut backup = FakeServer::default();
    let posted = primary.post("film.mkv", &data(200_000, 9), 20_000);
    backup.post("film.mkv", &data(200_000, 9), 20_000);
    // The primary server lost articles 3 and 7.
    primary.articles.remove(&posted.message_ids[2]);
    primary.articles.remove(&posted.message_ids[6]);
    let (primary, primary_addr) = primary.start().await;
    let (backup, backup_addr) = backup.start().await;
    let nzb = nzb::parse(&nzb_document(&[&posted.nzb_entry], None)).unwrap();

    let dir = folder("backup");
    let (_stop, cancel) = watch::channel(false);
    let report =
        fetch(&nzb.files, &[server(backup_addr, 1), server(primary_addr, 0)], &dir, &AtomicU64::new(0), cancel)
            .await
            .unwrap();

    assert!(report.is_complete(), "{report:?}");
    assert_eq!(std::fs::read(dir.join("film.mkv")).unwrap(), posted.data);
    assert_eq!(primary.bodies_served.load(Ordering::SeqCst), 8);
    assert_eq!(backup.bodies_served.load(Ordering::SeqCst), 2, "the backup is asked only for what is missing");
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_articles_are_counted_when_no_server_has_them() {
    let mut fake = FakeServer::default();
    let posted = fake.post("film.mkv", &data(100_000, 4), 10_000);
    fake.articles.remove(&posted.message_ids[4]);
    let (_fake, addr) = fake.start().await;
    let nzb = nzb::parse(&nzb_document(&[&posted.nzb_entry], None)).unwrap();

    let dir = folder("missing");
    let (_stop, cancel) = watch::channel(false);
    let report = fetch(&nzb.files, &[server(addr, 0)], &dir, &AtomicU64::new(0), cancel).await.unwrap();
    assert!(!report.is_complete());
    assert_eq!((report.files[0].missing, report.files[0].damaged, report.bad_articles()), (1, 0, 1));
    // The rest of the file is in place around the hole.
    let on_disk = std::fs::read(dir.join("film.mkv")).unwrap();
    assert_eq!(on_disk.len(), 100_000);
    assert_eq!(on_disk[..40_000], posted.data[..40_000]);
    assert_eq!(on_disk[50_000..], posted.data[50_000..]);
}

/// What was logged, as text.
#[derive(Clone, Default)]
struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn an_empty_article_is_missing_there_and_all_of_a_file_are_one_line_in_the_log() {
    let (mut primary, mut backup) = (FakeServer::default(), FakeServer::default());
    let posted = primary.post("film.mkv", &data(600_000, 9), 10_000);
    backup.post("film.mkv", &data(600_000, 9), 10_000);
    // The first server says that it has each of these, and sends one blank line. One is not what it should be.
    for id in &posted.message_ids[10..50] {
        primary.articles.insert(id.clone(), b"\r\n".to_vec());
    }
    primary.articles.insert(posted.message_ids[50].clone(), b"This was taken down.\r\n".to_vec());
    let ((_primary, one), (backup, two)) = (primary.start().await, backup.start().await);
    let nzb = nzb::parse(&nzb_document(&[&posted.nzb_entry], None)).unwrap();
    let dir = folder("empty");
    let (_stop, cancel) = watch::channel(false);

    let log = Log::default();
    let to = log.clone();
    let lines = tracing_subscriber::fmt().with_ansi(false).with_writer(move || to.clone()).finish();
    let listening = tracing::subscriber::set_default(lines);
    let report = fetch(&nzb.files, &[server(one, 0), server(two, 1)], &dir, &AtomicU64::new(0), cancel).await.unwrap();
    drop(listening);

    assert!(report.is_complete(), "{report:?}");
    assert_eq!(std::fs::read(dir.join("film.mkv")).unwrap(), posted.data);
    assert_eq!(backup.bodies_served.load(Ordering::SeqCst), 41, "the next server has them");
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let told: Vec<&str> = log.lines().filter(|line| line.contains("WARN")).collect();
    assert_eq!(told.len(), 1, "{log}");
    for part in ["server=fake0", "file=film.mkv", "articles=41", "of=60", "empty=40"] {
        assert!(told[0].contains(part), "{part}: {}", told[0]);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_is_checked() {
    let mut fake = FakeServer { login: Some(("ana".into(), "pw".into())), ..Default::default() };
    let posted = fake.post("a.bin", &data(5_000, 5), 5_000);
    let (_fake, addr) = fake.start().await;
    let nzb = nzb::parse(&nzb_document(&[&posted.nzb_entry], None)).unwrap();

    let mut wrong = server(addr, 0);
    wrong.username = "ana".into();
    wrong.password = "nope".into();
    assert!(matches!(nntp::test(&wrong).await, Err(NntpError::BadLogin)));

    // With a wrong password nothing arrives and the report says why.
    let dir = folder("login");
    let (_stop, cancel) = watch::channel(false);
    let report = fetch(&nzb.files, &[wrong.clone()], &dir, &AtomicU64::new(0), cancel).await.unwrap();
    assert_eq!(report.files[0].missing, 1);
    assert!(report.server_errors[0].contains("user name or password"), "{:?}", report.server_errors);

    let mut right = wrong;
    right.password = "pw".into();
    nntp::test(&right).await.unwrap();
    let dir = folder("login-ok");
    let (_stop, cancel) = watch::channel(false);
    assert!(fetch(&nzb.files, &[right], &dir, &AtomicU64::new(0), cancel).await.unwrap().is_complete());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_server_and_cancel() {
    let mut fake = FakeServer::default();
    let posted = fake.post("a.bin", &data(50_000, 6), 1_000);
    let (_fake, addr) = fake.start().await;
    let nzb = nzb::parse(&nzb_document(&[&posted.nzb_entry], None)).unwrap();
    let dir = folder("cancel");

    let (_stop, cancel) = watch::channel(false);
    assert!(matches!(fetch(&nzb.files, &[], &dir, &AtomicU64::new(0), cancel).await, Err(UsenetError::NoServer)));

    let (stop, cancel) = watch::channel(false);
    stop.send(true).unwrap();
    assert!(matches!(
        fetch(&nzb.files, &[server(addr, 0)], &dir, &AtomicU64::new(0), cancel).await,
        Err(UsenetError::Cancelled)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_off_download_goes_on_and_fetches_only_what_it_lacks() {
    use ar_usenet::fetch::{can_resume, fetch_resumable};

    let mut fake = FakeServer::default();
    let posted = fake.post("movie.mkv", &data(100_000, 7), 10_000);
    let other = fake.post("movie.nfo", &data(500, 8), 10_000);
    let (fake, addr) = fake.start().await;
    let nzb = nzb::parse(&nzb_document(&[&posted.nzb_entry, &other.nzb_entry], None)).unwrap();
    let dir = folder("resume");
    assert!(!can_resume(&nzb.files, &dir));

    // What a run that was cut off left behind: the file at its full size with the first six
    // of its ten parts in place, and the note that says so.
    let mut half = vec![0u8; 100_000];
    half[..60_000].copy_from_slice(&posted.data[..60_000]);
    std::fs::write(dir.join("movie.mkv"), &half).unwrap();
    let note = serde_json::json!({
        "signature": format!("2:11:{}", posted.message_ids[0]),
        "files": [{"file": "movie.mkv", "name": "movie.mkv"}, null],
        "done": [[0, 0], [0, 1], [0, 2], [0, 3], [0, 4], [0, 5]],
    });
    std::fs::write(dir.join(".alphareign-progress.json"), note.to_string()).unwrap();
    assert!(can_resume(&nzb.files, &dir));

    let progress = AtomicU64::new(0);
    let (_stop, cancel) = watch::channel(false);
    let report = fetch_resumable(&nzb.files, &[server(addr, 0)], &dir, &progress, cancel).await.unwrap();
    assert!(report.is_complete(), "{report:?}");
    assert_eq!(std::fs::read(dir.join("movie.mkv")).unwrap(), posted.data);
    assert_eq!(std::fs::read(dir.join("movie.nfo")).unwrap(), other.data);
    // Four parts of the movie and the one of the note file were fetched; the six on disk were not.
    assert_eq!(fake.bodies_served.load(Ordering::SeqCst), 5);
    // Progress counts the whole post, also what was there already.
    assert!(progress.load(Ordering::SeqCst) >= 100_000);
    // A finished download leaves no note behind.
    assert!(!dir.join(".alphareign-progress.json").exists());

    // A note of another post is not used.
    let dir = folder("resume-other");
    std::fs::write(
        dir.join(".alphareign-progress.json"),
        serde_json::json!({"signature": "9:9:x", "files": [], "done": []}).to_string(),
    )
    .unwrap();
    assert!(!can_resume(&nzb.files, &dir));
}

/// The files in `dir` and their bytes, leaving out the note of a download that goes on.
fn contents(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
        .filter(|(name, _)| !name.starts_with(".alphareign-progress"))
        .collect();
    all.sort();
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_stopped_halfway_and_started_again_ends_with_the_same_files_as_one_in_one_go() {
    use ar_usenet::fetch::{can_resume, fetch_resumable};

    let mut fake = FakeServer { body_delay: std::time::Duration::from_millis(15), ..FakeServer::default() };
    let video = fake.post("Made.Up.Film.2020.mkv", &data(300_000, 11), 10_000);
    let hidden = fake.post("a1b2c3d4e5", &data(120_000, 12), 10_000);
    let note = fake.post("Made.Up.Film.2020.nfo", &data(700, 13), 10_000);
    // A file the NZB does not name: only the yEnc header of its articles does.
    let unnamed = hidden.nzb_entry.replace("&quot;a1b2c3d4e5&quot;", "");
    let (fake, addr) = fake.start().await;
    let nzb = nzb::parse(&nzb_document(&[&video.nzb_entry, &unnamed, &note.nzb_entry], None)).unwrap();
    assert!(nzb.files[1].name.starts_with("file-"), "{}", nzb.files[1].name);
    let servers = [server(addr, 0)];

    // In one go.
    let whole = folder("one-go");
    let (_stop, cancel) = watch::channel(false);
    let report = fetch_resumable(&nzb.files, &servers, &whole, &AtomicU64::new(0), cancel).await.unwrap();
    assert!(report.is_complete(), "{report:?}");
    let expected = contents(&whole);
    assert_eq!(expected.len(), 3);
    assert!(expected.iter().any(|(name, bytes)| name == "a1b2c3d4e5" && *bytes == hidden.data));

    // Stopped halfway, as a restart of AlphaReign stops it, then started again.
    let cut = folder("cut-off");
    let before = fake.bodies_served.load(Ordering::SeqCst);
    let (stop, cancel) = watch::channel(false);
    let files = nzb.files.clone();
    let dir = cut.clone();
    let running =
        tokio::spawn(async move { fetch_resumable(&files, &servers, &dir, &AtomicU64::new(0), cancel).await });
    while fake.bodies_served.load(Ordering::SeqCst) - before < 22 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    stop.send(true).unwrap();
    assert!(matches!(running.await.unwrap(), Err(UsenetError::Cancelled)));
    assert!(can_resume(&nzb.files, &cut), "the cut-off run left a note to go on from");
    let served_before_restart = fake.bodies_served.load(Ordering::SeqCst) - before;

    let (_stop, cancel) = watch::channel(false);
    let report = fetch_resumable(&nzb.files, &[server(addr, 0)], &cut, &AtomicU64::new(0), cancel).await.unwrap();
    assert!(report.is_complete(), "{report:?}");
    assert_eq!(contents(&cut), expected, "the same files, names and bytes as in one go");
    // The second run did not fetch everything again.
    let total = fake.bodies_served.load(Ordering::SeqCst) - before;
    assert!(total < 2 * 44 && served_before_restart >= 22, "{served_before_restart} then {total} in all");
    let _ = std::fs::remove_dir_all(whole);
    let _ = std::fs::remove_dir_all(cut);
}

#[tokio::test(flavor = "multi_thread")]
async fn servers_of_the_same_rank_fill_in_for_each_other() {
    let (mut one, mut two) = (FakeServer::default(), FakeServer::default());
    let posted = one.post("film.mkv", &data(200_000, 9), 20_000);
    two.post("film.mkv", &data(200_000, 9), 20_000);
    // Each lacks what the other has.
    for (n, id) in posted.message_ids.iter().enumerate() {
        if n % 2 == 0 {
            one.articles.remove(id)
        } else {
            two.articles.remove(id)
        };
    }
    let ((_one, a), (_two, b)) = (one.start().await, two.start().await);
    let nzb = nzb::parse(&nzb_document(&[&posted.nzb_entry], None)).unwrap();
    let dir = folder("same-rank");
    let (_stop, cancel) = watch::channel(false);
    let servers = [server(a, 0), Server { id: 9, ..server(b, 0) }];
    let report = fetch(&nzb.files, &servers, &dir, &AtomicU64::new(0), cancel).await.unwrap();
    assert!(report.is_complete(), "{report:?}");
    assert_eq!(std::fs::read(dir.join("film.mkv")).unwrap(), posted.data);
}
