//! Downloads the articles of a post and writes each decoded part to its place on disk.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::content::Beginning;
use crate::nntp::{Connection, NntpError, Server};
use crate::nzb::{NzbFile, safe_file_name};
use crate::{UsenetError, yenc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedFile {
    pub name: String,
    pub path: Option<PathBuf>,
    pub segments: usize,
    /// Articles no server had.
    pub missing: usize,
    /// Articles that arrived but failed their size or CRC check.
    pub damaged: usize,
    /// The name its articles give it, which the NZB may give otherwise.
    pub inner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FetchReport {
    pub files: Vec<FetchedFile>,
    /// Problems with servers, for the admin: wrong password, refused connection.
    pub server_errors: Vec<String>,
}

/// Files a release works without: release notes, checksum lists, pictures and the like.
/// A hole in one of these is no reason to repair or to give the release up.
pub fn is_extra_file(name: &str) -> bool {
    const EXTRAS: &[&str] = &["nfo", "sfv", "txt", "url", "nzb", "srr", "srs", "diz", "jpg", "jpeg", "png", "md5"];
    name.rsplit_once('.').is_some_and(|(_, ext)| EXTRAS.contains(&ext.to_ascii_lowercase().as_str()))
}

impl FetchReport {
    /// The files that matter and have a missing or damaged article.
    pub fn bad_needed_files(&self) -> Vec<&FetchedFile> {
        self.files
            .iter()
            .filter(|f| !is_extra_file(&f.name) && (f.missing + f.damaged > 0 || f.path.is_none()))
            .collect()
    }

    /// Extra files that did not arrive whole. They are deleted, not repaired.
    pub fn bad_extra_files(&self) -> Vec<&FetchedFile> {
        self.files
            .iter()
            .filter(|f| is_extra_file(&f.name) && (f.missing + f.damaged > 0 || f.path.is_none()))
            .collect()
    }

    /// True when every article arrived and passed its check, so no repair is needed.
    pub fn is_complete(&self) -> bool {
        self.files.iter().all(|f| f.missing == 0 && f.damaged == 0 && f.path.is_some())
    }

    pub fn bad_articles(&self) -> usize {
        self.files.iter().map(|f| f.missing + f.damaged).sum()
    }

    pub fn total_articles(&self) -> usize {
        self.files.iter().map(|f| f.segments).sum()
    }
}

struct Slot {
    fallback_name: String,
    /// Whether the NZB gave a real file name, which then wins over the yEnc header.
    named_by_nzb: bool,
    file: Mutex<Option<(Arc<File>, PathBuf, String)>>,
    /// The name in its articles.
    inner: Mutex<Option<String>>,
    missing: AtomicUsize,
    damaged: AtomicUsize,
}

#[derive(Clone, Copy)]
struct Task {
    file: usize,
    segment: usize,
}

struct Shared<'a> {
    files: &'a [NzbFile],
    slots: Vec<Slot>,
    folder: &'a Path,
    queue: Mutex<VecDeque<Task>>,
    /// All but the first article of each file, as long as those were not looked at. The connections wait for it.
    held: Mutex<Option<VecDeque<Task>>>,
    /// Articles that were taken from the queue and are not settled yet.
    under_way: AtomicUsize,
    /// Articles this tier's servers could not supply, to try on the next tier.
    leftover: Mutex<Vec<Task>>,
    /// Parts that arrived with a failed CRC, kept in case no server has a good copy.
    damaged_parts: Mutex<BTreeMap<(usize, usize), yenc::Part>>,
    progress: &'a AtomicU64,
    /// Articles that are on disk, for the note that lets a cut-off download go on.
    done: Mutex<Vec<(usize, usize)>>,
    cancelled: AtomicBool,
    server_errors: Mutex<Vec<String>>,
    /// Articles that came empty or could not be decoded, by server and file. Told in one line for each.
    useless: Mutex<BTreeMap<(String, usize), Useless>>,
    /// Bytes of needed files that no server has, and how many may be lost before repair is
    /// out of reach. `None` never stops a download early.
    lost: AtomicU64,
    allowance: Option<u64>,
    /// Why the download was stopped before its end, when it was.
    stopped: Mutex<Option<UsenetError>>,
}

/// Articles of a file that one server sent and that are of no use.
struct Useless {
    articles: usize,
    empty: usize,
    first_segment: usize,
    /// Why the first of them is of no use.
    error: String,
}

/// Looks at the beginnings of the files of a post, and says why the rest is not worth fetching.
pub type FirstLook = Arc<dyn Fn(Vec<Beginning>) -> Result<(), UsenetError> + Send + Sync>;

/// What a download is checked for while it runs, so one that cannot end well stops early.
#[derive(Clone, Default)]
pub struct Checks {
    /// Asked once the first article of every file is here, before anything else is fetched.
    pub first_look: Option<FirstLook>,
    /// How many bytes repair can make good: the size of the recovery files. More lost than
    /// this and the download stops. `None` does not check.
    pub allowance: Option<u64>,
    /// Read the first part of a RAR archive as soon as it is there, to see a password or a fake.
    pub inspect_archive: bool,
    /// The release gave a password, so an archive that needs one is fine.
    pub has_password: bool,
    /// Keep the progress note on disk when article fetching finishes so a restart during repair
    /// or unpacking does not wipe the already-downloaded articles.
    pub keep_note_on_finish: bool,
}

const MAX_PART_FILE_SIZE: u64 = 500 * 1024 * 1024 * 1024;

fn write_at(file: &File, data: &[u8], offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(data, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut written = 0;
        while written < data.len() {
            written += file.seek_write(&data[written..], offset + written as u64)?;
        }
        Ok(())
    }
}

impl Shared<'_> {
    /// What a server sent for an article is of no use: another one is asked for it, as for one that is missing.
    fn is_useless(&self, server: &Server, task: Task, error: &dyn std::fmt::Display, empty: bool) {
        let mut useless = self.useless.lock().unwrap_or_else(|p| p.into_inner());
        let of_file = useless.entry((server.name.clone(), task.file)).or_insert_with(|| Useless {
            articles: 0,
            empty: 0,
            first_segment: task.segment + 1,
            error: error.to_string(),
        });
        of_file.articles += 1;
        of_file.empty += usize::from(empty);
    }

    /// One line in the log for each server and file with such articles.
    fn tell_useless(&self) {
        for ((server, file), useless) in std::mem::take(&mut *self.useless.lock().unwrap_or_else(|p| p.into_inner())) {
            let Useless { articles, empty, first_segment, error } = useless;
            let (file, of) = (&self.files[file].name, self.files[file].segments.len());
            tracing::warn!(%server, %file, articles, of, empty, first_segment, %error, "a server sent articles that are of no use");
        }
    }

    /// Note that no server has an article. When more is lost than repair can make good, the
    /// download stops: fetching the rest would only waste time.
    fn lose(&self, task: &Task) {
        let Some(allowance) = self.allowance else { return };
        let file = &self.files[task.file];
        // A release note or a checksum list is never needed, and indexers add such files that
        // were never posted. With hidden names they are told by their size.
        if is_extra_file(&file.name) || file.bytes() < 1_048_576 {
            return;
        }
        let lost = self.lost.fetch_add(file.segments[task.segment].bytes, Ordering::Relaxed)
            + file.segments[task.segment].bytes;
        // A server that could not be reached may be why: then nothing is said about the release.
        if lost > allowance && self.server_errors.lock().unwrap_or_else(|p| p.into_inner()).is_empty() {
            let mut stopped = self.stopped.lock().unwrap_or_else(|p| p.into_inner());
            if stopped.is_none() {
                *stopped = Some(UsenetError::Incomplete(if allowance == 0 {
                    "articles are missing and the post has nothing to repair it with".into()
                } else {
                    format!(
                        "too much is missing to repair: {} MB are gone and the recovery files cover {} MB",
                        lost / 1_048_576,
                        allowance / 1_048_576
                    )
                }));
            }
            self.cancelled.store(true, Ordering::Relaxed);
        }
    }

    /// The path of a file whose articles are all on disk, when it is.
    fn finished_path(&self, index: usize) -> Option<PathBuf> {
        let have =
            self.done.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|(file, _)| *file == index).count();
        if have < self.files[index].segments.len() {
            return None;
        }
        self.slots[index].file.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|(_, path, _)| path.clone())
    }

    /// Whether every first article that is to be had from the servers of this pass is here, and they wait to be looked at.
    fn beginnings_are_here(&self) -> bool {
        let queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        queue.is_empty()
            && self.under_way.load(Ordering::SeqCst) == 0
            && self.held.lock().unwrap_or_else(|p| p.into_inner()).is_some()
    }

    fn beginnings(&self) -> Vec<Beginning> {
        let done: std::collections::HashSet<usize> = {
            let done = self.done.lock().unwrap_or_else(|p| p.into_inner());
            // An NZB that lacks the first article of a file begins with a later one.
            done.iter()
                .filter(|(file, segment)| *segment == 0 && self.files[*file].segments[0].number <= 1)
                .map(|(file, _)| *file)
                .collect()
        };
        let about = |(index, (slot, file)): (usize, (&Slot, &NzbFile))| {
            let made = slot.file.lock().unwrap_or_else(|p| p.into_inner());
            Beginning {
                name: made.as_ref().map_or_else(|| slot.fallback_name.clone(), |(_, _, name)| name.clone()),
                inner: slot.inner.lock().unwrap_or_else(|p| p.into_inner()).clone(),
                path: made.as_ref().filter(|_| done.contains(&index)).map(|(_, path, _)| path.clone()),
                bytes: file.bytes(),
            }
        };
        self.slots.iter().zip(self.files).enumerate().map(about).collect()
    }

    fn take(&self) -> Option<Task> {
        let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        let task = queue.pop_front()?;
        self.under_way.fetch_add(1, Ordering::SeqCst);
        Some(task)
    }

    fn store(&self, task: Task, part: &yenc::Part) -> std::io::Result<()> {
        let end_offset = part
            .offset
            .checked_add(part.data.len() as u64)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "yEnc part offset overflows"))?;
        if part.file_size > MAX_PART_FILE_SIZE || end_offset > MAX_PART_FILE_SIZE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "yEnc part claims an unreasonably large file size",
            ));
        }
        let slot = &self.slots[task.file];
        slot.inner.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(|| part.name.clone());
        let file = {
            let mut guard = slot.file.lock().unwrap_or_else(|p| p.into_inner());
            if guard.is_none() {
                let name = if slot.named_by_nzb {
                    slot.fallback_name.clone()
                } else {
                    safe_file_name(&part.name).unwrap_or_else(|| slot.fallback_name.clone())
                };
                let path = unique_path(self.folder, &name);
                let file = File::options().write(true).create_new(true).open(&path)?;
                // Reserve the whole file so parts can be written in any order.
                file.set_len(part.file_size)?;
                *guard = Some((Arc::new(file), path, name));
            }
            guard.as_ref().map(|(file, _, _)| file.clone()).expect("just set")
        };
        write_at(&file, &part.data, part.offset)
    }
}

/// `folder/name`, or with a number added when that file already exists.
fn unique_path(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if !first.exists() {
        return first;
    }
    (2..).map(|n| folder.join(format!("{n}-{name}"))).find(|p| !p.exists()).expect("some number is free")
}

/// Set from the settings while a download runs: stop fetching for now, and how fast to fetch.
static PAUSED: AtomicBool = AtomicBool::new(false);
static LIMIT_BYTES_A_SECOND: AtomicU64 = AtomicU64::new(0);
/// The second that is being counted and the bytes fetched in it.
static WINDOW: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);

/// Tell every running download to wait (`paused`) and how fast it may fetch (0 is no limit).
pub fn set_pace(paused: bool, kilobytes_a_second: u64) {
    PAUSED.store(paused, Ordering::Relaxed);
    LIMIT_BYTES_A_SECOND.store(kilobytes_a_second.saturating_mul(1024), Ordering::Relaxed);
}

/// Count bytes that arrived and say how long to wait so the limit holds.
fn pause_for(bytes: u64) -> Option<std::time::Duration> {
    let limit = LIMIT_BYTES_A_SECOND.load(Ordering::Relaxed);
    if limit == 0 {
        return None;
    }
    let now = std::time::Instant::now();
    let mut window = WINDOW.lock().unwrap_or_else(|p| p.into_inner());
    let (start, so_far) = match *window {
        Some((start, so_far)) if now.duration_since(start).as_secs_f64() < 1.0 => (start, so_far),
        _ => (now, 0),
    };
    let total = so_far + bytes;
    *window = Some((start, total));
    // What is over the limit is paid for with time: twice the limit means one more second.
    (total > limit).then(|| {
        let over = (total - limit) as f64 / limit as f64;
        std::time::Duration::from_secs_f64((1.0 - now.duration_since(start).as_secs_f64()).max(0.0) + over.min(5.0))
    })
}

/// Counts an article that is under way until it is settled.
struct UnderWay<'a>(&'a AtomicUsize);

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn worker(shared: &Shared<'_>, server: &Server, last_tier: bool) {
    let mut connection: Option<Connection> = None;
    let mut failures_in_a_row = 0;
    loop {
        if shared.cancelled.load(Ordering::Relaxed) {
            break;
        }
        if PAUSED.load(Ordering::Relaxed) {
            // The connection is given back: a server closes one that says nothing for long.
            connection = None;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            continue;
        }
        let Some(task) = shared.take() else {
            let waits = shared.held.lock().unwrap_or_else(|p| p.into_inner()).is_some();
            if !waits {
                break;
            }
            // The beginnings are looked at; the connection is kept for what may follow.
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            continue;
        };
        // Settled when this round ends, whichever way.
        let _settled = UnderWay(&shared.under_way);

        if connection.is_none() {
            match Connection::open(server).await {
                Ok(opened) => connection = Some(opened),
                Err(error) => {
                    // Give the article back and stop this worker; the others may still be fine.
                    shared.queue.lock().unwrap_or_else(|p| p.into_inner()).push_front(task);
                    let mut errors = shared.server_errors.lock().unwrap_or_else(|p| p.into_inner());
                    let message = format!("{}: {error}", server.name);
                    if !errors.contains(&message) {
                        errors.push(message);
                    }
                    break;
                }
            }
        }
        let segment = &shared.files[task.file].segments[task.segment];
        let result = connection.as_mut().expect("opened above").body(&segment.message_id).await;
        match result {
            Ok(body) => {
                failures_in_a_row = 0;
                if let Some(wait) = pause_for(body.len() as u64) {
                    tokio::time::sleep(wait).await;
                }
                match yenc::decode(&body) {
                    Ok(part) if part.crc_ok != Some(false) => {
                        if let Err(error) = shared.store(task, &part) {
                            tracing::error!(%error, "could not write a downloaded part");
                            shared.slots[task.file].damaged.fetch_add(1, Ordering::Relaxed);
                        } else {
                            shared.done.lock().unwrap_or_else(|p| p.into_inner()).push((task.file, task.segment));
                        }
                        shared.progress.fetch_add(segment.bytes.max(part.data.len() as u64), Ordering::Relaxed);
                    }
                    // A bad copy: another server may have a good one. Keep this one as a fallback.
                    Ok(part) => {
                        shared
                            .damaged_parts
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .insert((task.file, task.segment), part);
                        shared.leftover.lock().unwrap_or_else(|p| p.into_inner()).push(task);
                    }
                    Err(error) => {
                        shared.is_useless(server, task, &error, false);
                        if last_tier {
                            shared.lose(&task);
                        }
                        shared.leftover.lock().unwrap_or_else(|p| p.into_inner()).push(task)
                    }
                }
            }
            Err(error @ (NntpError::Missing | NntpError::Empty)) => {
                if matches!(error, NntpError::Empty) {
                    shared.is_useless(server, task, &error, true);
                } else {
                    tracing::debug!(server = %server.name, file = %shared.files[task.file].name, segment = task.segment + 1, "the server does not have an article");
                }
                failures_in_a_row = 0;
                if last_tier {
                    shared.lose(&task);
                }
                shared.leftover.lock().unwrap_or_else(|p| p.into_inner()).push(task);
            }
            Err(error) => {
                // The connection is in an unknown state: drop it and try the article again.
                connection = None;
                failures_in_a_row += 1;
                if failures_in_a_row >= 3 {
                    tracing::warn!(server = %server.name, %error, "giving up on this connection after repeated errors");
                    shared.leftover.lock().unwrap_or_else(|p| p.into_inner()).push(task);
                    break;
                }
                shared.queue.lock().unwrap_or_else(|p| p.into_inner()).push_back(task);
            }
        }
    }
    if let Some(connection) = connection {
        connection.quit().await;
    }
}

/// The name of the note a download keeps of what it has on disk.
const PROGRESS_NOTE: &str = ".alphareign-progress.json";

/// What ties a note to one post: a note of another post in the same folder is not used.
fn signature(files: &[NzbFile]) -> String {
    let segments: usize = files.iter().map(|f| f.segments.len()).sum();
    let first = files.iter().flat_map(|f| f.segments.first()).map(|s| s.message_id.as_str()).next().unwrap_or("");
    format!("{}:{segments}:{first}", files.len())
}

/// Remove the progress note once repair and unpacking have finished.
pub fn clear_resume_note(folder: &Path) {
    let _ = std::fs::remove_file(folder.join(PROGRESS_NOTE));
}

/// True when `folder` holds the note of a cut-off download of `files`, so it can go on.
pub fn can_resume(files: &[NzbFile], folder: &Path) -> bool {
    read_note(files, folder).is_some()
}

/// The note: for each file its path, its name and the one in its articles once it was made, and the articles on disk.
type Note = (Vec<Option<(PathBuf, String, Option<String>)>>, Vec<(usize, usize)>);

fn read_note(files: &[NzbFile], folder: &Path) -> Option<Note> {
    let raw = std::fs::read_to_string(folder.join(PROGRESS_NOTE)).ok()?;
    let note: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if note["signature"].as_str() != Some(signature(files).as_str()) {
        return None;
    }
    let made: Vec<Option<(PathBuf, String, Option<String>)>> = note["files"]
        .as_array()?
        .iter()
        .map(|entry| {
            let name = entry["name"].as_str()?;
            // Only a file directly in the download folder, under the name the note gives.
            let path = folder.join(safe_file_name(entry["file"].as_str()?)?);
            path.is_file().then(|| (path, name.to_string(), entry["inner"].as_str().map(str::to_string)))
        })
        .collect();
    if made.len() != files.len() {
        return None;
    }
    let done = note["done"]
        .as_array()?
        .iter()
        .filter_map(|pair| Some((pair[0].as_u64()? as usize, pair[1].as_u64()? as usize)))
        .filter(|(file, segment)| {
            made.get(*file).is_some_and(Option::is_some) && *segment < files[*file].segments.len()
        })
        .collect();
    Some((made, done))
}

fn write_note(shared: &Shared<'_>) {
    let files: Vec<serde_json::Value> = shared
        .slots
        .iter()
        .map(|slot| match slot.file.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            Some((_, path, name)) => serde_json::json!({
                "file": path.file_name().map(|n| n.to_string_lossy().into_owned()),
                "name": name,
                "inner": slot.inner.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            }),
            None => serde_json::Value::Null,
        })
        .collect();
    let done = shared.done.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let note = serde_json::json!({"signature": signature(shared.files), "files": files, "done": done});
    // Written under another name first, so a cut at this moment leaves the old note whole.
    let partial = shared.folder.join(format!("{PROGRESS_NOTE}.part"));
    if std::fs::write(&partial, note.to_string()).is_ok() {
        let _ = std::fs::rename(partial, shared.folder.join(PROGRESS_NOTE));
    }
}

/// Download `files` into `folder`, trying servers in priority order.
///
/// `progress` counts bytes as they arrive. Turning `cancel` to true stops the download.
pub async fn fetch(
    files: &[NzbFile],
    servers: &[Server],
    folder: &Path,
    progress: &AtomicU64,
    cancel: watch::Receiver<bool>,
) -> Result<FetchReport, UsenetError> {
    fetch_with(files, servers, folder, progress, cancel, false, &Checks::default()).await
}

/// The same, keeping a note of what is on disk. A download that was cut off, and whose note
/// is in `folder`, goes on from there: what it has is not fetched again.
pub async fn fetch_resumable(
    files: &[NzbFile],
    servers: &[Server],
    folder: &Path,
    progress: &AtomicU64,
    cancel: watch::Receiver<bool>,
) -> Result<FetchReport, UsenetError> {
    fetch_with(files, servers, folder, progress, cancel, true, &Checks::default()).await
}

/// The same as [`fetch_resumable`], stopping early when the download cannot end well.
pub async fn fetch_checked(
    files: &[NzbFile],
    servers: &[Server],
    folder: &Path,
    progress: &AtomicU64,
    cancel: watch::Receiver<bool>,
    checks: &Checks,
) -> Result<FetchReport, UsenetError> {
    fetch_with(files, servers, folder, progress, cancel, true, checks).await
}

async fn fetch_with(
    files: &[NzbFile],
    servers: &[Server],
    folder: &Path,
    progress: &AtomicU64,
    mut cancel: watch::Receiver<bool>,
    resumable: bool,
    checks: &Checks,
) -> Result<FetchReport, UsenetError> {
    if servers.is_empty() {
        return Err(UsenetError::NoServer);
    }
    std::fs::create_dir_all(folder)?;
    let slots: Vec<Slot> = files
        .iter()
        .map(|file| Slot {
            fallback_name: file.name.clone(),
            named_by_nzb: file.named_by_subject,
            file: Mutex::new(None),
            inner: Mutex::new(None),
            missing: AtomicUsize::new(0),
            damaged: AtomicUsize::new(0),
        })
        .collect();
    let mut all: VecDeque<Task> = files
        .iter()
        .enumerate()
        .flat_map(|(file, f)| (0..f.segments.len()).map(move |segment| Task { file, segment }))
        .collect();
    // Go on from a cut-off download: open the files it made and leave out the articles it has.
    let mut already: Vec<(usize, usize)> = Vec::new();
    if resumable && let Some((made, done)) = read_note(files, folder) {
        let mut opened = vec![false; files.len()];
        for (index, entry) in made.into_iter().enumerate() {
            if let Some((path, name, inner)) = entry
                && let Ok(file) = File::options().write(true).open(&path)
            {
                *slots[index].inner.lock().unwrap_or_else(|p| p.into_inner()) = inner;
                *slots[index].file.lock().unwrap_or_else(|p| p.into_inner()) = Some((Arc::new(file), path, name));
                opened[index] = true;
            }
        }
        already = done.into_iter().filter(|(file, _)| opened[*file]).collect();
        let have: std::collections::HashSet<(usize, usize)> = already.iter().copied().collect();
        all.retain(|task| !have.contains(&(task.file, task.segment)));
        let bytes: u64 = already.iter().map(|(file, segment)| files[*file].segments[*segment].bytes).sum();
        progress.fetch_add(bytes, Ordering::Relaxed);
        tracing::info!(articles = already.len(), left = all.len(), "going on with a download that was cut off");
    }
    // The first article of each file comes first, and is looked at before the others are fetched.
    let held = checks.first_look.is_some().then(|| {
        let (first, rest) = all.iter().partition(|task| task.segment == 0);
        all = first;
        rest
    });
    let shared = Shared {
        files,
        slots,
        folder,
        queue: Mutex::new(all),
        held: Mutex::new(held),
        under_way: AtomicUsize::new(0),
        leftover: Mutex::new(Vec::new()),
        damaged_parts: Mutex::new(BTreeMap::new()),
        progress,
        done: Mutex::new(already),
        cancelled: AtomicBool::new(false),
        server_errors: Mutex::new(Vec::new()),
        useless: Mutex::new(BTreeMap::new()),
        lost: AtomicU64::new(0),
        allowance: checks.allowance,
        stopped: Mutex::new(None),
    };
    // The first part of a RAR archive is looked into once it is on disk.
    let mut to_inspect = checks
        .inspect_archive
        .then(|| files.iter().position(|file| crate::post::is_first_rar_volume(&file.name)))
        .flatten();

    let mut tiers: BTreeMap<i64, Vec<&Server>> = BTreeMap::new();
    for server in servers {
        tiers.entry(server.priority).or_default().push(server);
    }
    // Build passes: same-priority servers share the initial pass concurrently, then if any peer in
    // that priority had missing articles, each peer gets a dedicated fallback pass so articles
    // missed by one provider are still tried on the others in the same priority tier.
    let mut passes: Vec<Vec<&Server>> = Vec::new();
    for (_, tier) in tiers {
        if tier.len() > 1 {
            passes.push(tier.clone());
            for server in tier {
                passes.push(vec![server]);
            }
        } else {
            passes.push(tier);
        }
    }
    let tier_count = passes.len();
    for (index, tier) in passes.into_iter().enumerate() {
        let waiting = shared.queue.lock().unwrap_or_else(|p| p.into_inner()).len()
            + shared.held.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map_or(0, VecDeque::len);
        if waiting == 0 {
            break;
        }
        let last_tier = index + 1 == tier_count;
        let workers = tier.iter().flat_map(|server| {
            let count = server.connections.clamp(1, 100).min(waiting);
            (0..count).map(|_| worker(&shared, server, last_tier))
        });
        let run = futures(workers.collect());
        tokio::pin!(run);
        let mut note = tokio::time::interval(std::time::Duration::from_secs(5));
        let mut look = tokio::time::interval(std::time::Duration::from_secs(3));
        let mut first = tokio::time::interval(std::time::Duration::from_millis(20));
        let mut looking = true;
        loop {
            tokio::select! {
                _ = &mut run => break,
                _ = note.tick(), if resumable => write_note(&shared),
                _ = first.tick(), if looking => {
                    if shared.held.lock().unwrap_or_else(|p| p.into_inner()).is_none() {
                        looking = false;
                    } else if shared.beginnings_are_here() {
                        looking = false;
                        if let Some(reason) = look_at_beginnings(&shared, checks).await {
                            *shared.stopped.lock().unwrap_or_else(|p| p.into_inner()) = Some(reason);
                            shared.cancelled.store(true, Ordering::Relaxed);
                        }
                        let rest = shared.held.lock().unwrap_or_else(|p| p.into_inner()).take();
                        shared.queue.lock().unwrap_or_else(|p| p.into_inner()).extend(rest.unwrap_or_default());
                    }
                }
                _ = look.tick(), if to_inspect.is_some() => {
                    if let Some(path) = to_inspect.and_then(|index| shared.finished_path(index)) {
                        to_inspect = None;
                        let has_password = checks.has_password;
                        let found = tokio::task::spawn_blocking(move || {
                            crate::rarpeek::peek(&path)
                                .and_then(|peek| crate::rarpeek::problem(&peek, has_password))
                        })
                        .await
                        .ok()
                        .flatten();
                        if let Some(reason) = found {
                            *shared.stopped.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(UsenetError::Incomplete(reason));
                            shared.cancelled.store(true, Ordering::Relaxed);
                        }
                    }
                }
                changed = cancel.changed() => {
                    if changed.is_err() || *cancel.borrow() {
                        shared.cancelled.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        shared.tell_useless();
        if shared.cancelled.load(Ordering::Relaxed) {
            // Stopped because it cannot end well: that is a failed release, not a cancelled download.
            if let Some(reason) = shared.stopped.lock().unwrap_or_else(|p| p.into_inner()).take() {
                return Err(reason);
            }
            if resumable {
                write_note(&shared);
            }
            return Err(UsenetError::Cancelled);
        }
        // What this tier could not supply, plus what its workers never reached, goes to the next tier.
        let mut queue = shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        let mut leftover = shared.leftover.lock().unwrap_or_else(|p| p.into_inner());
        queue.extend(leftover.drain(..));
    }

    // The download ran to its end: keep the note when repair/unpack still follow, else remove it.
    if resumable {
        if checks.keep_note_on_finish {
            write_note(&shared);
        } else {
            clear_resume_note(folder);
        }
    }
    // Whatever is still queued could not be had from any server.
    let mut unfetched: Vec<Task> = shared.queue.lock().unwrap_or_else(|p| p.into_inner()).drain(..).collect();
    unfetched.extend(shared.held.lock().unwrap_or_else(|p| p.into_inner()).take().unwrap_or_default());
    let mut damaged_parts = std::mem::take(&mut *shared.damaged_parts.lock().unwrap_or_else(|p| p.into_inner()));
    // One line for each file, with the first of its articles.
    let mut lacking: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for task in &unfetched {
        let (count, first) = lacking.entry(task.file).or_insert((0, task.segment));
        (*count, *first) = (*count + 1, task.segment.min(*first));
    }
    for (file, (articles, first)) in lacking {
        tracing::warn!(
            file = %files[file].name,
            articles,
            of = files[file].segments.len(),
            first_segment = first + 1,
            message_id = %files[file].segments[first].message_id,
            "no server gave a good copy of these articles"
        );
    }
    for task in unfetched {
        match damaged_parts.remove(&(task.file, task.segment)) {
            // A damaged copy is better than a hole: repair needs fewer blocks for it.
            Some(part) => {
                let _ = shared.store(task, &part);
                shared.slots[task.file].damaged.fetch_add(1, Ordering::Relaxed);
            }
            None => {
                shared.slots[task.file].missing.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    let files = shared
        .slots
        .iter()
        .zip(files)
        .map(|(slot, file)| {
            let created = slot.file.lock().unwrap_or_else(|p| p.into_inner()).take();
            FetchedFile {
                name: created.as_ref().map(|(_, _, name)| name.clone()).unwrap_or_else(|| slot.fallback_name.clone()),
                path: created.map(|(_, path, _)| path),
                segments: file.segments.len(),
                missing: slot.missing.load(Ordering::Relaxed),
                damaged: slot.damaged.load(Ordering::Relaxed),
                inner: slot.inner.lock().unwrap_or_else(|p| p.into_inner()).take(),
            }
        })
        .collect();
    let server_errors = std::mem::take(&mut *shared.server_errors.lock().unwrap_or_else(|p| p.into_inner()));
    Ok(FetchReport { files, server_errors })
}

/// Why the rest of a post is not worth fetching, by how its files begin.
async fn look_at_beginnings(shared: &Shared<'_>, checks: &Checks) -> Option<UsenetError> {
    let (look, files) = (checks.first_look.clone()?, shared.beginnings());
    tokio::task::spawn_blocking(move || look(files)).await.ok()?.err()
}

/// Run all futures to the end, side by side on the current task.
async fn futures<F: Future<Output = ()>>(all: Vec<F>) {
    let mut pinned: Vec<_> = all.into_iter().map(|f| Box::pin(f)).collect();
    std::future::poll_fn(|cx| {
        pinned.retain_mut(|f| f.as_mut().poll(cx).is_pending());
        if pinned.is_empty() { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await
}

#[cfg(test)]
mod extra_tests {
    use super::*;

    fn file(name: &str, missing: usize) -> FetchedFile {
        FetchedFile {
            name: name.into(),
            path: Some(PathBuf::from(name)),
            segments: 3,
            missing,
            damaged: 0,
            inner: None,
        }
    }

    #[test]
    fn a_missing_release_note_does_not_need_repair() {
        let report = FetchReport { files: vec![file("movie.mkv", 0), file("Movie.NFO", 1)], server_errors: vec![] };
        assert!(!report.is_complete());
        assert!(report.bad_needed_files().is_empty());
        assert_eq!(report.bad_extra_files().len(), 1);
    }

    #[test]
    fn a_missing_part_of_the_video_needs_repair() {
        let report =
            FetchReport { files: vec![file("movie.part01.rar", 1), file("movie.nfo", 0)], server_errors: vec![] };
        assert_eq!(report.bad_needed_files().len(), 1);
        assert!(report.bad_extra_files().is_empty());
    }
}
