//! What AlphaReign is told when it starts.
//!
//! Three ways, in this order of precedence: a command-line flag, an environment variable, the
//! file `alphareign.yaml` beside the program. The file can also give any setting of the app and
//! the first admin account, as the environment can. Everything else is a setting in the database.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;
use serde::Deserialize;

#[derive(Parser, Debug)]
#[command(name = "alphareign", version, about = "AlphaReign Server: one app for your whole media stack")]
pub struct Cli {
    /// Folder for the database, logs and cache. Default: `data` in the folder the program is in.
    #[arg(long, env = "AR_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// One folder for the media: a folder per library (Movies, Series) and a downloads folder.
    /// Point Plex and Jellyfin at the library folders inside it. Default: `media` in the folder
    /// the program is in, unless another one is set in the app.
    #[arg(long, env = "AR_MEDIA_DIR")]
    pub media_dir: Option<PathBuf>,

    /// Address to listen on.
    #[arg(long, env = "AR_HOST")]
    pub host: Option<IpAddr>,

    /// Port to listen on. Default: the port set in the app, 8282 at first.
    #[arg(long, env = "AR_PORT")]
    pub port: Option<u16>,

    /// Log level: error, warn, info, debug or trace.
    #[arg(long, env = "AR_LOG_LEVEL")]
    pub log_level: Option<String>,

    /// The file with start-up values. Default: `alphareign.yaml` in the folder the program is in.
    #[arg(long, env = "AR_CONFIG", value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Print every environment variable AlphaReign reads, with what it is for, and stop.
    #[arg(long)]
    pub env_help: bool,

    /// Ask the AlphaReign that runs with these start-up values whether it answers, and stop: exit
    /// code 0 when it does. For a container's health check.
    #[arg(long)]
    pub healthcheck: bool,

    /// Give a user a new password, print it, and stop. For an admin who cannot sign in any more.
    #[arg(long, value_name = "USERNAME")]
    pub reset_password: Option<String>,

    /// Put a backup of the database back, and stop. The database of now is kept beside it.
    #[arg(long, value_name = "FILE")]
    pub restore: Option<PathBuf>,
}

/// `alphareign.yaml`. Every key may be left out.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    data_dir: Option<PathBuf>,
    media_dir: Option<PathBuf>,
    host: Option<IpAddr>,
    port: Option<u16>,
    log_level: Option<String>,
    /// The admin account made at the first start, when no account exists.
    admin_username: Option<String>,
    admin_password: Option<String>,
    /// Settings of the app by their key, such as `jit.keep_ahead: 3`. They are fixed, as when
    /// given in the environment.
    #[serde(default)]
    settings: HashMap<String, serde_yaml::Value>,
    /// Libraries, indexers, Usenet servers and media servers to make when they are not there.
    #[serde(default)]
    libraries: Vec<crate::seed::Library>,
    #[serde(default)]
    indexers: Vec<crate::seed::Indexer>,
    #[serde(default)]
    usenet_servers: Vec<crate::seed::UsenetServer>,
    #[serde(default)]
    media_servers: Vec<crate::seed::MediaServer>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    /// A media folder given at start. It cannot be changed in the app.
    pub media_dir: Option<PathBuf>,
    /// Where the media goes when no folder was given at start and none is set in the app.
    pub default_media_dir: PathBuf,
    pub host: IpAddr,
    pub log_level: String,
    /// The admin account from the file, as (user name, password).
    pub admin: Option<(String, String)>,
    /// What the file asks to be made when it is not there yet.
    pub seed: crate::seed::Seed,
    /// Settings given by a flag, under the name of their environment variable. They go
    /// before the environment.
    flags: HashMap<String, String>,
    /// Settings given by the file, in the same way. The environment goes before them.
    file: HashMap<String, String>,
}

impl Config {
    pub fn load(cli: Cli) -> Result<Self> {
        let program_dir = program_dir()?;
        // A file that was named must be there; the usual one may be missing. Relative paths inside
        // the file are resolved against the folder the file itself sits in.
        let (file, file_dir) = match &cli.config {
            Some(path) => {
                let full = std::path::absolute(path).unwrap_or_else(|_| path.clone());
                let dir = full.parent().map(Path::to_path_buf).unwrap_or_else(|| program_dir.clone());
                (read_file(path)?.with_context(|| format!("{} is not there", path.display()))?, dir)
            }
            None => (read_file(&program_dir.join("alphareign.yaml"))?.unwrap_or_default(), program_dir.clone()),
        };
        let resolve_file_path = |dir: PathBuf| if dir.is_relative() { file_dir.join(dir) } else { dir };
        let data_dir = cli
            .data_dir
            .map(|dir| std::path::absolute(&dir).unwrap_or(dir))
            .or_else(|| file.data_dir.map(resolve_file_path))
            .unwrap_or_else(|| program_dir.join("data"));
        let data_dir = std::path::absolute(&data_dir).unwrap_or(data_dir);
        std::fs::create_dir_all(&data_dir)
            .with_context(|| format!("cannot create the data folder {}", data_dir.display()))?;

        let mut given = HashMap::new();
        for (key, value) in &file.settings {
            if !ar_db::settings::definitions().iter().any(|def| def.key == key) {
                anyhow::bail!("alphareign.yaml: there is no setting named {key}. `alphareign --env-help` lists them.");
            }
            let text = match value {
                serde_yaml::Value::String(text) => text.clone(),
                serde_yaml::Value::Bool(value) => value.to_string(),
                serde_yaml::Value::Number(value) => value.to_string(),
                _ => anyhow::bail!("alphareign.yaml: the setting {key} must be a text, a number, or true or false."),
            };
            given.insert(ar_db::settings::env_name(key), text);
        }
        // The port is a setting of the app too; one given at start goes before it and is shown as fixed.
        let mut flags = HashMap::new();
        if let Some(port) = cli.port {
            flags.insert(ar_db::settings::env_name("port"), port.to_string());
        }
        if let Some(port) = file.port {
            given.insert(ar_db::settings::env_name("port"), port.to_string());
        }
        let admin = match (file.admin_username, file.admin_password) {
            (Some(username), Some(password)) => Some((username, password)),
            (None, None) => None,
            _ => anyhow::bail!("alphareign.yaml: admin_username and admin_password must be given together."),
        };
        Ok(Self {
            host: cli.host.or(file.host).unwrap_or(IpAddr::from([0, 0, 0, 0])),
            log_level: cli.log_level.or(file.log_level).unwrap_or_else(|| "info".into()),
            media_dir: cli
                .media_dir
                .map(|dir| std::path::absolute(&dir).unwrap_or(dir))
                .or_else(|| file.media_dir.map(resolve_file_path))
                .map(|dir| std::path::absolute(&dir).unwrap_or(dir)),
            default_media_dir: program_dir.join("media"),
            data_dir,
            admin,
            seed: crate::seed::Seed {
                libraries: file.libraries,
                indexers: file.indexers,
                usenet_servers: file.usenet_servers,
                media_servers: file.media_servers,
            },
            flags,
            file: given,
        })
    }

    /// The settings of the app: what is stored, and over it what was given at start.
    pub fn settings(&self, db: ar_db::Db) -> ar_db::DbResult<ar_db::Settings> {
        ar_db::Settings::load_with(db, |name| {
            self.flags.get(name).cloned().or_else(|| std::env::var(name).ok()).or_else(|| self.file.get(name).cloned())
        })
    }

    /// The address the running program can be asked at. Reads the database without opening it as
    /// the program does: that would change it to this version.
    pub fn own_address(&self) -> std::net::SocketAddr {
        let name = ar_db::settings::env_name("port");
        let given = self
            .flags
            .get(&name)
            .cloned()
            .or_else(|| std::env::var(&name).ok())
            .or_else(|| self.file.get(&name).cloned());
        let saved = || {
            use ar_db::rusqlite::{Connection, OpenFlags};
            let conn = Connection::open_with_flags(self.database_path(), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
            conn.query_row("SELECT value FROM setting WHERE key = 'port'", [], |r| r.get::<_, String>(0)).ok()
        };
        let port = given.or_else(saved).and_then(|text| text.trim().parse().ok()).unwrap_or(8282);
        let host = match self.host {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::from([127, 0, 0, 1]),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::from(std::net::Ipv6Addr::LOCALHOST),
            ip => ip,
        };
        std::net::SocketAddr::new(host, port)
    }

    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("alphareign.db")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    /// Create the folders AlphaReign manages.
    pub fn create_layout(&self) -> Result<()> {
        let logs = self.logs_dir();
        ar_db::closed::create_folder(&logs).with_context(|| format!("cannot create {}", logs.display()))?;
        let cache = self.data_dir.join("cache");
        std::fs::create_dir_all(&cache).with_context(|| format!("cannot create {}", cache.display()))
    }

    /// The folders of the downloads. `inside`: the folder in the media folder they are in, when that is mounted higher
    /// than it was.
    pub fn create_downloads(&self, inside: Option<&str>) -> Result<()> {
        let media = self.media_dir.as_ref().unwrap_or(&self.default_media_dir);
        for kind in ["usenet", "torrents"] {
            let path = ar_db::media::downloads(media, inside).join(kind);
            std::fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;
        }
        Ok(())
    }
}

fn read_file(path: &Path) -> Result<Option<FileConfig>> {
    if !path.exists() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    // An empty file, or one with only comments, gives nothing.
    if text.lines().all(|line| line.trim().is_empty() || line.trim_start().starts_with('#')) {
        return Ok(Some(FileConfig::default()));
    }
    serde_yaml::from_str(&text).map(Some).with_context(|| format!("{} is not valid", path.display()))
}

/// The folder the program file is in. `data` and `media` are made there unless other folders
/// are given: a person puts AlphaReign in the folder where everything should be kept.
fn program_dir() -> Result<PathBuf> {
    let program =
        std::env::current_exe().context("cannot find where AlphaReign is; pass --data-dir and --media-dir")?;
    let folder =
        program.parent().context("cannot find the folder AlphaReign is in; pass --data-dir and --media-dir")?;
    Ok(folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(dir: &Path) -> Cli {
        Cli {
            data_dir: Some(dir.to_path_buf()),
            media_dir: None,
            host: None,
            port: None,
            log_level: None,
            // A file that the test writes, so that one beside the test program is never read.
            config: Some(dir.join("alphareign.yaml")),
            reset_password: None,
            restore: None,
            env_help: false,
            healthcheck: false,
        }
    }

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    impl std::ops::Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    fn temp(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("alphareign-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn port_of(config: &Config) -> i64 {
        config.settings(ar_db::Db::open_temp().unwrap()).unwrap().get_int("port")
    }

    #[test]
    fn defaults_then_file_then_flag() {
        let dir = temp("order");
        std::fs::write(dir.join("alphareign.yaml"), "# nothing yet\n").unwrap();
        let config = Config::load(cli(&dir)).unwrap();
        assert_eq!(port_of(&config), 8282);
        assert!(config.default_media_dir.ends_with("media"));
        assert_eq!(config.media_dir, None);

        std::fs::write(
            dir.join("alphareign.yaml"),
            "port: 9000\nmedia_dir: media\nadmin_username: admin\nadmin_password: a-long-password\nsettings:\n  jit.keep_ahead: 5\n  jit.enabled: true\n",
        )
        .unwrap();
        let config = Config::load(cli(&dir)).unwrap();
        assert_eq!(port_of(&config), 9000);
        assert_eq!(config.admin, Some(("admin".into(), "a-long-password".into())));
        let settings = config.settings(ar_db::Db::open_temp().unwrap()).unwrap();
        assert_eq!(settings.get_int("jit.keep_ahead"), 5);
        assert!(settings.get_bool("jit.enabled"));
        // What the file gives cannot be changed in the app.
        assert!(settings.set("jit.keep_ahead", serde_json::json!(2)).is_err());
        // With a media folder given, the downloads are made in it.
        config.create_layout().unwrap();
        config.create_downloads(None).unwrap();
        assert!(dir.join("logs").is_dir());
        assert!(config.media_dir.as_ref().unwrap().join("downloads/usenet").is_dir());

        let mut flags = cli(&dir);
        flags.port = Some(9100);
        assert_eq!(port_of(&Config::load(flags).unwrap()), 9100);
    }

    #[test]
    fn a_broken_file_is_an_error() {
        let dir = temp("broken");
        for text in ["port: many\n", "prot: 9000\n", "settings:\n  jit.keep_ahed: 3\n", "admin_username: admin\n"] {
            std::fs::write(dir.join("alphareign.yaml"), text).unwrap();
            assert!(Config::load(cli(&dir)).is_err(), "{text}");
        }
        // A file that was named and is not there.
        std::fs::remove_file(dir.join("alphareign.yaml")).unwrap();
        assert!(Config::load(cli(&dir)).is_err());
    }
}
