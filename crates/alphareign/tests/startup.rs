//! Starts the real program and checks what a person sets from outside: where the folders are,
//! the port, the file `alphareign.yaml`, and environment variables.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// A folder with the program in it, as a person who downloaded it would have.
struct Install {
    root: PathBuf,
    dir: PathBuf,
    cwd: PathBuf,
}

impl Install {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("alphareign-e2e-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("app");
        let cwd = root.join("cwd");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        // The real path, so that it can be compared with what the program reports.
        let root = root.canonicalize().unwrap();
        let dir = app.canonicalize().unwrap();
        let cwd = cwd.canonicalize().unwrap();
        let built = Path::new(env!("CARGO_BIN_EXE_alphareign"));
        let program = dir.join("alphareign");
        // On a Mac each test has a copy, which costs no space there: when one link to a program that was just
        // built is deleted while the system still checks it, the system kills those started by the other links.
        if cfg!(target_os = "macos") || std::fs::hard_link(built, &program).is_err() {
            std::fs::copy(built, &program).unwrap();
        }
        Self { root, dir, cwd }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.join(relative)
    }

    fn write(&self, relative: &str, text: &str) {
        std::fs::write(self.path(relative), text).unwrap();
    }

    /// The program with none of this machine's AlphaReign variables.
    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = Command::new(self.path("alphareign"));
        for (name, _) in std::env::vars() {
            if name.starts_with("AR_") {
                command.env_remove(name);
            }
        }
        // Started from another folder: where the program is counts, not where it is started from.
        // Each test gets its own folder instead of the shared system temp folder.
        command.current_dir(&self.cwd).args(args).envs(env.iter().copied());
        command
    }

    /// Start it and wait until it answers on `port`.
    fn start(&self, port: u16, args: &[&str], env: &[(&str, &str)]) -> Running {
        let said = self.cwd.join("said.txt");
        let out = std::fs::File::create(&said).unwrap();
        let err = out.try_clone().unwrap();
        let child = self.command(args, env).stdout(out).stderr(err).spawn().unwrap();
        let mut running = Running { child, port };
        let started = Instant::now();
        loop {
            if let Some(answer) = get(port, "/api/v1/setup") {
                assert!(answer.contains("needsSetup"), "{answer}");
                return running;
            }
            if let Some(status) = running.child.try_wait().unwrap() {
                let said = std::fs::read_to_string(&said).unwrap_or_default();
                panic!("AlphaReign stopped at once with {status}: {said}");
            }
            assert!(started.elapsed() < Duration::from_secs(60), "AlphaReign did not answer on port {port}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Run it to its end: for a start that must fail, and for flags that print and stop.
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        self.command(args, env).output().unwrap()
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Running {
    child: Child,
    port: u16,
}

impl Running {
    fn setup(&self) -> String {
        get(self.port, "/api/v1/setup").expect("AlphaReign answers")
    }

    /// Stop it as `docker stop` and Ctrl-C do, and wait until it has ended.
    fn stop(mut self) {
        let _ = Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status();
        let started = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(started.elapsed() < Duration::from_secs(40), "AlphaReign did not stop");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A port nothing listens on now, below those the system gives out by itself, so that no connection of another
/// program takes it between two starts of one test. It is not tried by listening on it: on a Mac a program that
/// another test starts at that moment can inherit the listener, and then keeps the port.
fn free_port() -> u16 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = u64::from(std::process::id()) * 37 + NEXT.fetch_add(1, Ordering::Relaxed);
        let port = 12_000 + (n % 20_000) as u16;
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
}

/// The answer to a GET, or `None` when nothing listens there.
fn get(port: u16, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    Some(answer)
}

/// The status of a POST with a JSON body, and the answer.
fn post(port: u16, path: &str, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("AlphaReign listens");
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let status = answer.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
    (status, answer)
}

fn listens(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

#[test]
fn with_nothing_given_data_and_media_are_beside_the_program() {
    let install = Install::new("defaults");
    let port = free_port();
    let running = install.start(port, &["--host", "127.0.0.1", "--port", &port.to_string()], &[]);
    assert!(running.setup().contains("\"needsSetup\":true"));
    for made in ["data/alphareign.db", "data/logs", "data/cache", "media/downloads/usenet", "media/downloads/torrents"]
    {
        assert!(install.path(made).exists(), "{made} was not made");
    }
    // Nothing else appears: no folder in the place it was started from, no file of its own making.
    let mut entries: Vec<String> = std::fs::read_dir(&install.dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, ["alphareign", "data", "media"]);
    running.stop();
}

#[test]
fn the_file_gives_folders_port_admin_and_settings() {
    let install = Install::new("file");
    let port = free_port();
    let store = install.path("elsewhere/store");
    let library = install.path("elsewhere/library");
    install.write(
        "alphareign.yaml",
        &format!(
            "data_dir: {}\nmedia_dir: {}\nhost: 127.0.0.1\nport: {port}\nlog_level: warn\n\
             admin_username: admin\nadmin_password: a-long-password\n\
             settings:\n  general.instance_name: From the file\n  jit.enabled: true\n  jit.keep_ahead: 5\n",
            store.display(),
            library.display()
        ),
    );
    let running = install.start(port, &[], &[]);
    let setup = running.setup();
    assert!(setup.contains("\"instanceName\":\"From the file\""), "{setup}");
    // The admin account of the file is there, so the set-up page is not asked for.
    assert!(setup.contains("\"needsSetup\":false"), "{setup}");
    assert!(store.join("alphareign.db").is_file());
    assert!(library.join("downloads/usenet").is_dir());
    assert!(!install.path("data").exists() && !install.path("media").exists());
    running.stop();

    // What the file gives is in force and cannot be changed in the app.
    let settings =
        ar_db::Settings::load_with(ar_db::Db::open(&store.join("alphareign.db")).unwrap(), |_| None).unwrap();
    assert_eq!(settings.get_int("jit.keep_ahead"), 3, "the file's value is not written into the database");
}

#[test]
fn the_environment_gives_folders_port_admin_and_settings() {
    let install = Install::new("env");
    let port = free_port().to_string();
    let (store, library) = (install.path("env-data"), install.path("env-media"));
    install.write("tmdb-key", "a-key-from-a-file\n");
    let key_file = install.path("tmdb-key");
    let running = install.start(
        port.parse().unwrap(),
        &[],
        &[
            ("AR_DATA_DIR", store.to_str().unwrap()),
            ("AR_MEDIA_DIR", library.to_str().unwrap()),
            ("AR_HOST", "127.0.0.1"),
            ("AR_PORT", &port),
            ("AR_ADMIN_USERNAME", "admin"),
            ("AR_ADMIN_PASSWORD", "a-long-password"),
            ("AR_GENERAL_INSTANCE_NAME", "From the environment"),
            ("AR_METADATA_TMDB_API_KEY_FILE", key_file.to_str().unwrap()),
        ],
    );
    let setup = running.setup();
    assert!(setup.contains("\"instanceName\":\"From the environment\""), "{setup}");
    assert!(setup.contains("\"needsSetup\":false"), "{setup}");
    assert!(store.join("alphareign.db").is_file());
    assert!(library.join("downloads/torrents").is_dir());
    assert!(!install.path("data").exists() && !install.path("media").exists());
    running.stop();
}

#[test]
fn a_flag_goes_before_the_environment_which_goes_before_the_file() {
    let install = Install::new("order");
    let (file_port, env_port, flag_port) = (free_port(), free_port(), free_port());
    // The data folder is inside this run's own folder: a relative one would land in the folder the
    // program is started from, the temp folder every test run on this computer shares.
    let file_data = install.path("file-data");
    install.write(
        "alphareign.yaml",
        &format!(
            "host: 127.0.0.1\nport: {file_port}\ndata_dir: {}\nsettings:\n  general.instance_name: File\n",
            file_data.display()
        ),
    );
    let env_port_text = env_port.to_string();
    let env_data = install.path("env-data");
    let env = [
        ("AR_PORT", env_port_text.as_str()),
        ("AR_DATA_DIR", env_data.to_str().unwrap()),
        ("AR_GENERAL_INSTANCE_NAME", "Environment"),
    ];

    // The file alone.
    let running = install.start(file_port, &[], &[]);
    assert!(running.setup().contains("\"instanceName\":\"File\""));
    assert!(file_data.join("alphareign.db").is_file());
    running.stop();

    // The environment over the file.
    let running = install.start(env_port, &[], &env);
    assert!(running.setup().contains("\"instanceName\":\"Environment\""));
    assert!(!listens(file_port));
    assert!(env_data.join("alphareign.db").is_file());
    running.stop();

    // A flag over both.
    let flag_data = install.path("flag-data");
    let running =
        install.start(flag_port, &["--port", &flag_port.to_string(), "--data-dir", flag_data.to_str().unwrap()], &env);
    assert!(!listens(env_port) && !listens(file_port));
    assert!(flag_data.join("alphareign.db").is_file());
    running.stop();
}

#[test]
fn the_file_makes_libraries_indexers_and_servers_once() {
    let install = Install::new("seed");
    let port = free_port();
    install.write("news-password", "a-password-from-a-file\n");
    let yaml = |indexer_url: &str| {
        format!(
            "host: 127.0.0.1\nport: {port}\n\
             libraries:\n  - name: Movies\n    kind: movie\n  - name: Kids Movies\n    kind: movie\n    folder: Kids/Movies\n    quality: 1080p\n  \
             - name: Anime\n    kind: anime\n    retention: keep\n\
             indexers:\n  - name: Geek\n    kind: newznab\n    url: {indexer_url}\n    api_key: a-key\n\
             usenet_servers:\n  - name: News\n    host: news.example.com\n    username: me\n    password_file: {}\n    connections: 20\n\
             media_servers:\n  - name: Den\n    kind: jellyfin\n    url: http://jellyfin.lan:8096\n    token: a-token\n",
            install.path("news-password").display()
        )
    };
    install.write("alphareign.yaml", &yaml("https://indexer.example.com"));
    install.start(port, &[], &[]).stop();
    let rows = |sql: &str| -> Vec<String> {
        let db = ar_db::Db::open(&install.path("data/alphareign.db")).unwrap();
        let conn = db.read().unwrap();
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(
        rows("SELECT name || ':' || kind || ':' || folder || ':' || is_default FROM library ORDER BY id"),
        ["Movies:movie:Movies:1", "Kids Movies:movie:Kids/Movies:0", "Anime:anime:Anime:1"]
    );
    assert_eq!(
        rows("SELECT name || ' ' || url || ' ' || api_key FROM indexer"),
        ["Geek https://indexer.example.com a-key"]
    );
    assert_eq!(
        rows("SELECT name || ' ' || host || ' ' || port || ' ' || tls || ' ' || connections FROM usenet_server"),
        ["News news.example.com 563 1 20"]
    );
    assert_eq!(rows("SELECT password FROM usenet_server"), ["a-password-from-a-file"]);
    assert_eq!(
        rows("SELECT kind || ' ' || name || ' ' || url || ' ' || token FROM media_server"),
        ["jellyfin Den http://jellyfin.lan:8096 a-token"]
    );
    for folder in ["media/Movies", "media/Kids/Movies", "media/Anime"] {
        assert!(install.path(folder).is_dir(), "{folder} was not made");
    }

    // A second start makes nothing twice, and what is there is not changed by the file.
    install.write("alphareign.yaml", &yaml("https://another.example.com"));
    install.start(port, &[], &[]).stop();
    assert_eq!(rows("SELECT count(*) || '' FROM library"), ["3"]);
    assert_eq!(rows("SELECT url FROM indexer"), ["https://indexer.example.com"]);

    // An entry that cannot be used stops the start and is named.
    install.write("alphareign.yaml", "libraries:\n  - name: Films\n    kind: film\n");
    let output = install.run(&["--host", "127.0.0.1", "--port", &port.to_string()], &[]);
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr).into_owned() + &String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("Films"), "{said}");
}

/// A container gets the folder above its media folder mounted in the same place, to see what lies beside it.
#[test]
fn the_media_folder_can_be_mounted_one_folder_higher() {
    let install = Install::new("higher");
    let port = free_port();
    let yaml = format!("host: 127.0.0.1\nport: {port}\nlibraries:\n  - name: Movies\n    kind: movie\n");
    install.write("alphareign.yaml", &yaml);
    let media = install.path("media");
    let higher = [("AR_MEDIA_DIR", media.to_str().unwrap())];
    install.start(port, &[], &higher).stop();
    let open = || ar_db::Db::open(&install.path("data/alphareign.db")).unwrap();
    let folder =
        || -> String { open().read().unwrap().query_row("SELECT folder FROM library", [], |r| r.get(0)).unwrap() };
    let film = "Movies/Invented (1999)/Invented (1999).mkv";
    std::fs::create_dir_all(media.join(film).parent().unwrap()).unwrap();
    std::fs::write(media.join(film), "a film").unwrap();
    open()
        .write()
        .execute_batch(
            "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'movie', 1, 'Invented', 'invented', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'on_disk', 1);
             INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
             VALUES (1, 1, 'Invented (1999)/Invented (1999).mkv', 6, 1);",
        )
        .unwrap();
    let mount = |inside: &std::path::Path| {
        let other = install.path("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::rename(&media, other.join(inside)).unwrap();
        std::fs::rename(&other, &media).unwrap();
    };
    mount("house".as_ref());
    std::fs::create_dir_all(media.join("old/films")).unwrap();
    install.start(port, &[], &higher).stop();
    assert_eq!(folder(), "house/Movies");
    assert!(media.join("house").join(film).is_file());
    // Nothing was made beside the folder, and the downloads are where they were.
    let names = |folder: &std::path::Path| {
        let all = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
        all.collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>()
    };
    assert_eq!(names(&media), ["house", "old"]);
    assert_eq!(names(&media.join("house")), ["Movies", "downloads"]);
    // So it stays.
    install.start(port, &[], &higher).stop();
    assert_eq!((folder().as_str(), names(&media)), ("house/Movies", vec!["house".to_string(), "old".to_string()]));
    // Mounted as before, it is as before.
    let house = media.join("house");
    install.start(port, &[], &[("AR_MEDIA_DIR", house.to_str().unwrap())]).stop();
    assert_eq!(folder(), "Movies");
    assert_eq!(names(&house), ["Movies", "downloads"]);
}

#[test]
fn another_file_can_be_named() {
    let install = Install::new("named");
    let port = free_port();
    install.write("alphareign.yaml", "port: 1\n");
    install.write("mine.yaml", &format!("host: 127.0.0.1\nport: {port}\n"));
    let mine = install.path("mine.yaml");
    install.start(port, &["--config", mine.to_str().unwrap()], &[]).stop();
    install.start(port, &[], &[("AR_CONFIG", mine.to_str().unwrap())]).stop();
}

#[test]
fn the_port_set_in_the_app_is_used_at_the_next_start() {
    let install = Install::new("port");
    let (first, second) = (free_port(), free_port());
    let host = ["--host", "127.0.0.1"];
    install.start(first, &[host[0], host[1], "--port", &first.to_string()], &[]).stop();
    // What Settings, General, Port does.
    {
        let db = ar_db::Db::open(&install.path("data/alphareign.db")).unwrap();
        let settings = ar_db::Settings::load_with(db, |_| None).unwrap();
        settings.set("port", serde_json::json!(second)).unwrap();
    }
    let running = install.start(second, &host, &[]);
    assert!(!listens(first));
    running.stop();
    // A port given at start still goes before it.
    install.start(first, &host, &[("AR_PORT", &first.to_string())]).stop();
}

#[test]
fn what_is_kept_is_there_again_after_a_new_start() {
    let install = Install::new("again");
    let port = free_port().to_string();
    let args = ["--host", "127.0.0.1", "--port", port.as_str()];
    let admin = [("AR_ADMIN_USERNAME", "admin"), ("AR_ADMIN_PASSWORD", "a-long-password")];
    install.start(port.parse().unwrap(), &args, &admin).stop();
    // The same folders with nothing in the environment, as after an update of the program.
    let running = install.start(port.parse().unwrap(), &args, &[]);
    assert!(running.setup().contains("\"needsSetup\":false"));
    running.stop();
}

#[test]
fn a_value_that_cannot_be_used_stops_the_start_and_is_named() {
    let install = Install::new("bad");
    let port = free_port().to_string();
    let args = ["--host", "127.0.0.1", "--port", port.as_str()];
    let said = |output: Output| {
        assert!(!output.status.success(), "the start should have failed");
        String::from_utf8_lossy(&output.stderr).into_owned() + &String::from_utf8_lossy(&output.stdout)
    };

    assert!(said(install.run(&args, &[("AR_JIT_KEEP_AHEAD", "many")])).contains("AR_JIT_KEEP_AHEAD"));
    assert!(said(install.run(&["--host", "127.0.0.1"], &[("AR_PORT", "70000")])).contains("70000"));
    assert!(said(install.run(&args, &[("AR_ADMIN_USERNAME", "admin")])).contains("AR_ADMIN_PASSWORD"));
    assert!(said(install.run(&args, &[("AR_METADATA_TMDB_API_KEY_FILE", "/no/such/file")])).contains("/no/such/file"));

    install.write("alphareign.yaml", "prot: 9000\n");
    assert!(said(install.run(&args, &[])).contains("alphareign.yaml"));
    install.write("alphareign.yaml", "settings:\n  jit.keep_ahed: 3\n");
    assert!(said(install.run(&args, &[])).contains("jit.keep_ahed"));
    install.write("alphareign.yaml", "settings:\n  jit.keep_ahead: 500\n");
    assert!(said(install.run(&args, &[])).contains("AR_JIT_KEEP_AHEAD"));
    std::fs::remove_file(install.path("alphareign.yaml")).unwrap();
    assert!(said(install.run(&["--config", "/no/such/alphareign.yaml"], &[])).contains("/no/such/alphareign.yaml"));
    assert!(!listens(port.parse().unwrap()));
}

#[test]
fn env_help_lists_the_start_up_variables_and_every_setting() {
    let install = Install::new("help");
    let output = install.run(&["--env-help"], &[]);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    for name in ["AR_DATA_DIR", "AR_MEDIA_DIR", "AR_HOST", "AR_PORT", "AR_CONFIG", "AR_ADMIN_USERNAME"] {
        assert!(text.contains(name), "{name} is not listed");
    }
    for (name, _) in ar_db::settings::env_list() {
        assert!(text.contains(&format!("`{name}`")), "{name} is not listed");
    }
    // Printing the list makes no folders.
    assert!(!install.path("data").exists());
}

#[test]
fn wrong_sign_ins_are_refused_after_a_few_and_a_right_one_still_works_for_another_account() {
    let install = Install::new("guess");
    let port = free_port();
    let running = install.start(
        port,
        &["--host", "127.0.0.1", "--port", &port.to_string()],
        &[("AR_ADMIN_USERNAME", "admin"), ("AR_ADMIN_PASSWORD", "a-long-password")],
    );
    let sign_in = |user: &str, password: &str| {
        post(port, "/api/v1/auth/login", &format!(r#"{{"username":"{user}","password":"{password}"}}"#))
    };
    // Five wrong passwords are answered as wrong.
    for _ in 0..5 {
        assert_eq!(sign_in("admin", "a-wrong-password").0, 401);
    }
    // Then even the right password has to wait, and the answer says for how long.
    let (status, answer) = sign_in("admin", "a-long-password");
    assert_eq!(status, 429, "{answer}");
    assert!(answer.contains("Too many wrong sign-ins"), "{answer}");
    // Another name is not held up: it is told that the name or password is wrong.
    assert_eq!(sign_in("somebody", "a-wrong-password").0, 401);
    running.stop();

    // The count is not kept over a new start: the admin is not locked out for good.
    let running = install.start(port, &["--host", "127.0.0.1", "--port", &port.to_string()], &[]);
    assert_eq!(sign_in("admin", "a-long-password").0, 200);
    running.stop();
}

#[test]
fn a_restore_keeps_the_newest_changes_of_a_database_that_was_not_closed() {
    let install = Install::new("restore");
    let port = free_port();
    let args = ["--host", "127.0.0.1", "--port", &port.to_string()];
    // A backup from before the admin account was made.
    install.start(port, &args, &[]).stop();
    std::fs::copy(install.path("data/alphareign.db"), install.path("backup.db")).unwrap();
    // The account is made, and the program is killed before it can close its database.
    let running = install.start(port, &args, &[]);
    let (status, body) = post(port, "/api/v1/setup", r#"{"username":"admin","password":"a-long-password"}"#);
    assert_eq!(status, 200, "{body}");
    drop(running);
    assert!(install.path("data/alphareign.db-wal").exists(), "the test needs changes that are only in the log");

    let backup = install.path("backup.db");
    let restored = install.run(&["--restore", backup.to_str().unwrap()], &[]);
    assert!(restored.status.success(), "{}", String::from_utf8_lossy(&restored.stderr));
    let users = |file: &str| -> i64 {
        ar_db::rusqlite::Connection::open(install.path(file))
            .unwrap()
            .query_row("SELECT count(*) FROM user", [], |r| r.get(0))
            .unwrap()
    };
    // The copy that was kept has the account; what was put back does not.
    assert_eq!(users("data/alphareign.db.before-restore"), 1);
    assert_eq!(users("data/alphareign.db"), 0);
}

#[cfg(unix)]
#[test]
fn what_an_older_version_left_open_to_others_is_closed_at_the_start_and_said_once() {
    use std::os::unix::fs::PermissionsExt;
    let install = Install::new("closed");
    let port = free_port();
    let args = ["--host", "127.0.0.1", "--port", &port.to_string()];
    let rights = |file: &str| std::fs::metadata(install.path(file)).unwrap().permissions().mode() & 0o777;
    let open = |file: &str, mode| {
        std::fs::set_permissions(install.path(file), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let said = || {
        let said = std::fs::read_to_string(install.cwd.join("said.txt")).unwrap();
        (
            said.matches("other accounts on this computer could read").count(),
            said.matches("could not change that").count(),
        )
    };

    // A new one is closed from the beginning.
    let running = install.start(port, &args, &[]);
    assert_eq!(said(), (0, 0));
    for file in ["data/alphareign.db", "data/alphareign.db-wal", "data/alphareign.db-shm"] {
        assert_eq!(rights(file), 0o600, "{file}");
    }
    assert_eq!(rights("data/logs"), 0o700);
    // Killed, so that the log of the database stays.
    drop(running);

    std::fs::copy(install.path("data/alphareign.db"), install.path("data/alphareign.v70.bak")).unwrap();
    std::fs::create_dir_all(install.path("media/Films")).unwrap();
    for (file, mode) in [
        ("data/alphareign.db", 0o644),
        ("data/alphareign.db-wal", 0o644),
        ("data/alphareign.v70.bak", 0o644),
        ("data/logs", 0o755),
        ("data", 0o755),
        ("media/Films", 0o775),
    ] {
        open(file, mode);
    }
    install.start(port, &args, &[]).stop();
    assert_eq!(said(), (1, 0));
    for (file, mode) in [
        ("data/alphareign.db", 0o600),
        ("data/alphareign.v70.bak", 0o600),
        ("data/logs", 0o700),
        ("data", 0o755),
        ("media/Films", 0o775),
    ] {
        assert_eq!(rights(file), mode, "{file}");
    }
    install.start(port, &args, &[]).stop();
    assert_eq!(said(), (0, 0));

    // A backup that came back from a stick, readable by everybody.
    std::fs::copy(install.path("data/alphareign.db"), install.path("backup.db")).unwrap();
    open("backup.db", 0o644);
    let backup = install.path("backup.db");
    let restored = install.run(&["--restore", backup.to_str().unwrap()], &[]);
    assert!(restored.status.success(), "{}", String::from_utf8_lossy(&restored.stderr));
    assert_eq!((rights("data/alphareign.db"), rights("data/alphareign.db.before-restore")), (0o600, 0o600));
    install.start(port, &args, &[]).stop();
}
