//! Files that hold passwords, tokens and keys: only the account AlphaReign runs as may read them.
//!
//! New ones are made so from their first byte. What an older version left open is closed at the start, before SQLite
//! opens anything: opening and closing a database file beside SQLite would drop its locks.
//!
//! Asking for the rights when a file is made is not enough. Where the folder hands an access list down to what is made
//! in it, as on a Synology and where somebody set that up on a Mac, the list counts and not what was asked for. So the
//! rights are set once more on the open file, which takes the list away, before anything is written into it.
//!
//! On Windows nothing is done here: there a file has the rights of the folder it is in.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Make a file that only its owner can read. It must not be there yet.
pub fn create_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    unix::only_mine(&file, 0o600);
    Ok(file)
}

/// Make a file that only its owner can read, for somebody else to write into. One that is there is closed. It never
/// fails: where it cannot be made, the one who writes into it says why.
pub fn ready_file(path: &Path) {
    if create_file(path).is_err() {
        #[cfg(unix)]
        let _ = unix::close(path, unix::me(), &unix::set_rights);
    }
}

/// What SQLite keeps beside a database gets the rights of the database from SQLite. On a Mac that leaves an access list
/// of the folder in place, and this takes it away. By the name: to open the files here would drop SQLite's locks.
pub(crate) fn close_beside(database: &Path) {
    #[cfg(target_os = "macos")]
    for ending in ["-wal", "-shm"] {
        let mut name = database.as_os_str().to_owned();
        name.push(ending);
        unix::drop_access_list(Path::new(&name));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = database;
}

/// Make a folder that only its owner can look into. One that is there keeps its rights.
pub fn create_folder(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Err(_) if path.is_dir() => Ok(()),
        Err(error) => Err(error),
        Ok(()) => {
            // What is made in it later gets no access list from it either.
            #[cfg(unix)]
            if let Ok(folder) = File::open(path) {
                unix::only_mine(&folder, 0o700);
            }
            Ok(())
        }
    }
}

/// Copy a file that holds secrets to one that is not there yet. The rights of `from` do not come along.
pub fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = File::open(from)?;
    let mut target = create_file(to)?;
    io::copy(&mut source, &mut target)?;
    target.sync_all()
}

/// What [`close_data_folder`] did.
#[derive(Debug, Default)]
pub struct Report {
    /// Files and folders that others could read, and now cannot.
    pub closed: Vec<PathBuf>,
    /// Those that stay open, and why.
    pub open: Vec<(PathBuf, String)>,
}

/// Whether a file of this name is AlphaReign's own.
#[cfg(unix)]
type IsOurs = fn(&str) -> bool;

/// The folders in the data folder that AlphaReign makes for files with secrets, and which files in them are its own.
/// The notes on torrents hold the addresses of trackers, which have a person's key in them, and so can a log.
#[cfg(unix)]
const FOLDERS: [(&str, IsOurs); 3] = [
    ("backups", |name| name.starts_with("alphareign-") && name.ends_with(".db")),
    ("torrent-state", |_| true),
    ("logs", |name| name.starts_with("alphareign") && name.ends_with(".log")),
];

/// True for the database, what SQLite keeps beside it, and every copy AlphaReign makes of it in the data folder.
#[cfg(unix)]
fn is_database(name: &str) -> bool {
    let name = ["-wal", "-shm", "-journal"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name);
    let of_a_version = name.strip_prefix("alphareign.v").is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit()) && (rest.ends_with(".bak") || rest.ends_with(".bak.part"))
    });
    // The last ones are of a restore that was cut off.
    let others = [
        "alphareign.db",
        "alphareign.db.before-restore",
        "takeover-list.db",
        "takeover-list-2.db",
        "alphareign.db.restoring",
        "alphareign.db.replaced",
        "alphareign.db.before-restore.new",
        "alphareign.db.before-restore.old",
    ];
    of_a_version || others.contains(&name)
}

/// Close what an older version left open to others. It never fails: where rights cannot be changed, that is said
/// once and AlphaReign goes on. To be called before the database is opened.
pub fn close_data_folder(data_dir: &Path) -> Report {
    #[cfg(unix)]
    let report = unix::close_all(data_dir, unix::me(), &unix::set_rights);
    #[cfg(not(unix))]
    let report = {
        let _ = data_dir;
        Report::default()
    };
    if !report.closed.is_empty() {
        tracing::info!(
            changed = report.closed.len(),
            "other accounts on this computer could read files of AlphaReign that hold passwords and keys; now only the account it runs as can"
        );
    }
    if let Some((first, why)) = report.open.first() {
        tracing::warn!(
            files = report.open.len(),
            first = %first.display(),
            %why,
            "files that hold passwords and keys can be read by other accounts, and AlphaReign could not change that. It goes on as before. Let only the account AlphaReign runs as into the data folder; on a share or a mount, that is set where it is shared or mounted"
        );
    }
    report
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    /// How rights are set. A test puts a disk here that cannot.
    type SetRights<'a> = &'a dyn Fn(&Path, u32) -> io::Result<()>;

    pub fn set_rights(path: &Path, mode: u32) -> io::Result<()> {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }

    /// Set the rights on an open file or folder that was just made, and take away the access list it got from its folder.
    /// A disk or share that cannot is no reason to fail: what stays open is said at the start.
    pub fn only_mine(file: &File, mode: u32) {
        let _ = file.set_permissions(std::fs::Permissions::from_mode(mode));
        #[cfg(target_os = "macos")]
        mac::drop_access_list(file);
    }

    #[cfg(target_os = "macos")]
    pub use mac::drop_access_list_at as drop_access_list;

    /// Elsewhere the rights and the access list are one thing. On a Mac the list stays when the rights are set.
    #[cfg(target_os = "macos")]
    mod mac {
        use std::ffi::{CString, c_char, c_int, c_void};
        use std::fs::File;
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;

        /// `ACL_TYPE_EXTENDED` of sys/acl.h, the only kind a Mac has.
        const EXTENDED: c_int = 0x100;

        unsafe extern "C" {
            fn acl_init(count: c_int) -> *mut c_void;
            fn acl_free(list: *mut c_void) -> c_int;
            fn acl_set_fd_np(fd: c_int, list: *mut c_void, kind: c_int) -> c_int;
            fn acl_set_link_np(path: *const c_char, kind: c_int, list: *mut c_void) -> c_int;
        }

        /// Hand an empty access list to `set`.
        fn with_empty_list(set: impl FnOnce(*mut c_void)) {
            // SAFETY: the list is made here, given to one call that only reads it, and freed once.
            unsafe {
                let list = acl_init(1);
                if !list.is_null() {
                    set(list);
                    acl_free(list);
                }
            }
        }

        pub fn drop_access_list(file: &File) {
            // SAFETY: the file is open for as long as the call takes.
            with_empty_list(|list| unsafe {
                acl_set_fd_np(file.as_raw_fd(), list, EXTENDED);
            });
        }

        pub fn drop_access_list_at(path: &Path) {
            let Ok(path) = CString::new(path.as_os_str().as_bytes()) else { return };
            // SAFETY: the path ends with a zero and lives as long as the call takes.
            with_empty_list(|list| unsafe {
                acl_set_link_np(path.as_ptr(), EXTENDED, list);
            });
        }
    }

    /// The account AlphaReign runs as.
    pub fn me() -> u32 {
        // SAFETY: it only returns a number, and cannot fail.
        unsafe { libc::geteuid() }
    }

    /// Whether AlphaReign can read and write it.
    fn reach(path: &Path, folder: bool) -> (bool, bool) {
        if folder {
            return (std::fs::read_dir(path).is_ok(), std::fs::metadata(path.join(".")).is_ok());
        }
        (File::open(path).is_ok(), OpenOptions::new().write(true).open(path).is_ok())
    }

    /// Take the rights of others away. True when something changed; an error says why it stays open.
    pub fn close(path: &Path, me: u32, set: SetRights) -> Result<bool, String> {
        let Ok(meta) = std::fs::metadata(path) else { return Ok(false) };
        let mode = meta.mode() & 0o7777;
        if mode & 0o077 == 0 {
            return Ok(false);
        }
        // AlphaReign may be let in only as one of the group, or as anybody: then closing would lock it out.
        if me != 0 && meta.uid() != me {
            return Err("it belongs to another account than the one AlphaReign runs as".into());
        }
        let before = reach(path, meta.is_dir());
        set(path, mode & 0o700).map_err(|error| error.to_string())?;
        if std::fs::metadata(path).is_ok_and(|now| now.mode() & 0o077 != 0) {
            return Err("the disk or share it is on does not keep rights".into());
        }
        // Not even the administrator of a container can read everything.
        if reach(path, meta.is_dir()) != before {
            let _ = set(path, mode);
            return Err("AlphaReign itself could not use it any more".into());
        }
        Ok(true)
    }

    pub fn close_all(data_dir: &Path, me: u32, set: SetRights) -> Report {
        let mut report = Report::default();
        let mut look = |path: PathBuf| match close(&path, me, set) {
            Ok(true) => report.closed.push(path),
            Ok(false) => {}
            Err(why) => report.open.push((path, why)),
        };
        // Links are left alone, but for the database itself: where they lead is the owner's.
        let files = |folder: &Path, ours: &dyn Fn(&str) -> bool| -> Vec<PathBuf> {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            let mut files: Vec<PathBuf> = entries
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .filter(|entry| ours(&entry.file_name().to_string_lossy()))
                .map(|entry| entry.path())
                .collect();
            files.sort();
            files
        };
        let database = data_dir.join("alphareign.db");
        if database.is_symlink() {
            look(database);
        }
        files(data_dir, &is_database).into_iter().for_each(&mut look);
        let disk = std::fs::metadata(data_dir).map(|meta| meta.dev()).ok();
        for (name, ours) in FOLDERS {
            let folder = data_dir.join(name);
            let files = files(&folder, &ours);
            // Nobody could get at what is in a closed folder: that is no change to tell of. The log and the notes on
            // torrents are made anew all the time, open as such files are.
            if std::fs::metadata(&folder).is_ok_and(|meta| meta.mode() & 0o077 == 0) {
                for file in files {
                    let _ = close(&file, me, set);
                }
                continue;
            }
            files.into_iter().for_each(&mut look);
            // A link, or another disk mounted here, is a folder the owner chose: its rights are theirs.
            if std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir() && Some(meta.dev()) == disk) {
                look(folder);
            }
        }
        report
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{Db, TempFolder};
    use rusqlite::Connection;
    use std::os::unix::fs::PermissionsExt;

    fn rights(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn write(path: &Path, mode: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "made up").unwrap();
        unix::set_rights(path, mode).unwrap();
    }

    /// A data folder as older versions left it. Returns what holds secrets and what does not.
    fn older(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let secret = [
            "alphareign.db",
            "alphareign.db-wal",
            "alphareign.db-shm",
            "alphareign.v79.bak",
            "alphareign.v79.2.bak",
            "alphareign.v80.bak.part",
            "alphareign.db.before-restore",
            "alphareign.db.before-restore-wal",
            "takeover-list-2.db",
            "backups/alphareign-2026-12-31-010203.db",
            "torrent-state/session.json",
            "logs/alphareign.2026-12-31.log",
        ];
        let other = [
            "alphareign.lock",
            "alphareign.version-notes.txt",
            "notes.txt",
            "backups/mine.txt",
            "logs/mine.txt",
            "cache/images/a.jpg",
            "media/Films/A Film (1999)/A Film (1999).mkv",
        ];
        let all = |names: &[&str], mode| -> Vec<PathBuf> {
            names
                .iter()
                .map(|name| {
                    write(&dir.join(name), mode);
                    dir.join(name)
                })
                .collect()
        };
        let made = (all(&secret, 0o644), all(&other, 0o664));
        for folder in ["", "backups", "torrent-state", "logs", "cache", "media", "media/Films"] {
            unix::set_rights(&dir.join(folder), 0o755).unwrap();
        }
        made
    }

    #[test]
    fn what_an_older_version_left_open_is_closed_once_and_nothing_else_is_touched() {
        let dir = TempFolder::new();
        let (secret, other) = older(dir.path());
        let report = close_data_folder(dir.path());
        assert!(report.open.is_empty(), "{report:?}");
        assert_eq!(report.closed.len(), secret.len() + 3);
        for file in &secret {
            assert_eq!(rights(file), 0o600, "{}", file.display());
        }
        for file in &other {
            assert_eq!(rights(file), 0o664, "{}", file.display());
        }
        for (folder, mode) in [
            ("backups", 0o700),
            ("torrent-state", 0o700),
            ("logs", 0o700),
            ("", 0o755),
            ("cache", 0o755),
            ("media/Films", 0o755),
        ] {
            assert_eq!(rights(&dir.path().join(folder)), mode, "{folder}");
        }
        // The next start has nothing to do and says nothing.
        let again = close_data_folder(dir.path());
        assert!(again.closed.is_empty() && again.open.is_empty(), "{again:?}");
        write(&dir.path().join("logs/alphareign.2027-01-01.log"), 0o644);
        assert!(close_data_folder(dir.path()).closed.is_empty());
        assert_eq!(rights(&dir.path().join("logs/alphareign.2027-01-01.log")), 0o600);
        // An empty folder, and one that is not there.
        assert!(close_data_folder(TempFolder::new().path()).closed.is_empty());
        assert!(close_data_folder(&dir.path().join("nowhere")).open.is_empty());
    }

    #[test]
    fn a_disk_that_keeps_no_rights_is_said_and_nothing_fails() {
        let dir = TempFolder::new();
        let (secret, _) = older(dir.path());
        let refuses = |_: &Path, _: u32| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        let ignores = |_: &Path, _: u32| Ok(());
        for set in [&refuses as &dyn Fn(&Path, u32) -> io::Result<()>, &ignores] {
            let report = unix::close_all(dir.path(), unix::me(), set);
            assert!(report.closed.is_empty());
            assert_eq!(report.open.len(), secret.len() + 3);
            assert!(secret.iter().all(|file| rights(file) == 0o644));
        }
    }

    #[test]
    fn alphareign_never_locks_itself_out() {
        let dir = TempFolder::new();
        let (secret, _) = older(dir.path());
        // The files belong to another account, which lets this one in as one of its group.
        let report = unix::close_all(dir.path(), unix::me() + 1, &unix::set_rights);
        assert!(report.closed.is_empty());
        assert!(report.open[0].1.contains("another account"), "{report:?}");
        assert!(secret.iter().all(|file| rights(file) == 0o644));
        if unix::me() == 0 {
            return; // The administrator can read everything here, so the rest cannot be played.
        }
        // Closing takes more away than it should: it is put back.
        let too_much = |path: &Path, mode: u32| unix::set_rights(path, if mode & 0o077 == 0 { 0 } else { mode });
        let report = unix::close_all(dir.path(), unix::me(), &too_much);
        assert!(report.closed.is_empty(), "{report:?}");
        assert!(report.open.iter().all(|(_, why)| why.contains("itself")));
        assert!(secret.iter().all(|file| rights(file) == 0o644));
    }

    #[test]
    fn a_folder_the_owner_chose_keeps_its_rights() {
        let (dir, theirs) = (TempFolder::new(), TempFolder::new());
        write(&theirs.path().join("alphareign-2026-12-31-010203.db"), 0o644);
        write(&theirs.path().join("holiday.jpg"), 0o644);
        unix::set_rights(theirs.path(), 0o755).unwrap();
        std::os::unix::fs::symlink(theirs.path(), dir.path().join("backups")).unwrap();
        close_data_folder(dir.path());
        assert_eq!(rights(&theirs.path().join("alphareign-2026-12-31-010203.db")), 0o600);
        assert_eq!(rights(&theirs.path().join("holiday.jpg")), 0o644);
        assert_eq!(rights(theirs.path()), 0o755);
        // A new backup there is closed too, and the folder stays as it is.
        let db = Db::open(&dir.path().join("alphareign.db")).unwrap();
        let written = db.backup(&dir.path().join("backups"), 3, 0).unwrap().unwrap();
        assert_eq!((rights(&written), rights(theirs.path())), (0o600, 0o755));
    }

    #[test]
    fn a_new_database_and_all_that_comes_of_it_is_closed() {
        let dir = TempFolder::new();
        let path = dir.path().join("alphareign.db");
        let db = Db::open(&path).unwrap();
        db.write().execute("CREATE TABLE made_up (x)", []).unwrap();
        let backups = dir.path().join("backups");
        let backup = db.backup(&backups, 3, 0).unwrap().unwrap();
        for file in [&path, &dir.path().join("alphareign.db-wal"), &dir.path().join("alphareign.db-shm"), &backup] {
            assert_eq!(rights(file), 0o600, "{}", file.display());
        }
        assert_eq!(rights(&backups), 0o700);
        // The copies are closed also where the database itself could not be.
        unix::set_rights(&path, 0o644).unwrap();
        let second = db.backup(&backups, 3, 0).unwrap().unwrap();
        assert_eq!(rights(&second), 0o600);
    }

    /// Let a folder hand down that everybody may read, as a shared folder of a NAS does. False when that cannot be
    /// done here.
    fn hands_down_an_access_list(folder: &Path) -> bool {
        let mut command = if cfg!(target_os = "macos") {
            let mut command = std::process::Command::new("/bin/chmod");
            command.args(["+a", "everyone allow read,write,execute,file_inherit,directory_inherit"]);
            command
        } else {
            let mut command = std::process::Command::new("setfacl");
            command.args(["-d", "-m", "u::rwx,g::rwx,o::rwx"]);
            command
        };
        command.arg(folder).status().is_ok_and(|status| status.success())
    }

    /// What `ls` shows before the name: with a `+` where there is an access list.
    fn shown(path: &Path) -> String {
        let out = std::process::Command::new("ls").arg("-lde").arg(path).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().map(|line| line.trim().to_string()).collect::<Vec<_>>().join("; ")
    }

    #[test]
    fn nothing_new_takes_over_the_access_list_of_its_folder() {
        let dir = TempFolder::new();
        if !hands_down_an_access_list(dir.path()) {
            eprintln!("no folder here hands down an access list: not tested");
            return;
        }
        let open =
            |path: &Path| rights(path) & 0o077 != 0 || (cfg!(target_os = "macos") && shown(path).contains("everyone"));
        // So it is without the care taken here.
        let bare = dir.path().join("bare");
        std::fs::write(&bare, "").unwrap();
        assert!(open(&bare), "{}", shown(&bare));

        let file = dir.path().join("empty");
        drop(create_file(&file).unwrap());
        let log = dir.path().join("today.log");
        ready_file(&log);
        let copy = dir.path().join("copy");
        copy_file(&bare, &copy).unwrap();
        // The notes on torrents are written by another library into the folder that is made for them.
        let notes = dir.path().join("torrent-state");
        create_folder(&notes).unwrap();
        std::fs::write(notes.join("session.json"), "{}").unwrap();

        let path = dir.path().join("alphareign.db");
        let db = Db::open(&path).unwrap();
        db.write().execute("CREATE TABLE made_up (x)", []).unwrap();
        let backups = dir.path().join("backups");
        let backup = db.backup(&backups, 3, 0).unwrap().unwrap();
        let [wal, shm] = ["-wal", "-shm"].map(|ending| dir.path().join(format!("alphareign.db{ending}")));
        for path in [&file, &log, &copy, &notes, &path, &wal, &shm, &backups, &backup] {
            assert!(!open(path), "{}: {}", path.display(), shown(path));
        }
        // By a library that asks for nothing: no list, and nobody gets into the folder.
        assert!(!shown(&notes.join("session.json")).contains("everyone"), "{}", shown(&notes.join("session.json")));
    }

    #[test]
    fn a_copy_before_a_migration_is_closed_from_its_first_byte() {
        let dir = TempFolder::new();
        let handed = hands_down_an_access_list(dir.path());
        let path = dir.path().join("alphareign.db");
        drop(Db::open(&path).unwrap());
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 81).unwrap();
        // The newest migration cannot run again; the copy is made before it is tried.
        let _ = Db::open(&path);
        let copy = dir.path().join("alphareign.v81.bak");
        assert_eq!(rights(&copy), 0o600, "{}", shown(&copy));
        assert!(!handed || !shown(&copy).contains("everyone"), "{}", shown(&copy));
    }

    #[test]
    fn a_copy_does_not_take_the_rights_of_what_it_is_of() {
        let dir = TempFolder::new();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        write(&from, 0o644);
        copy_file(&from, &to).unwrap();
        assert_eq!((std::fs::read_to_string(&to).unwrap().as_str(), rights(&to)), ("made up", 0o600));
        assert!(copy_file(&from, &to).is_err(), "one that is there is not written over");
    }
}
