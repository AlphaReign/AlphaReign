//! Moving over, part 3: the Go (docs/takeover.md). Carries out a list, title by title, and can take that back.
//!
//! What is intended is written down before the disk is touched. So a start of the server after a kill finds every file
//! under its old or its new name, and goes on.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ar_db::rusqlite::{self, Connection, OptionalExtension, params};
use ar_db::{Db, now};
use ar_lifecycle::JOB_LIBRARY_CHANGED;
use ar_mediaservers::MediaServers;
use ar_sources::{AppKind, AppTitle, Connections, Ids};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::hands::{self, Stands, Trouble};
use crate::into::{self, Copied};
use crate::list::{AppRead, Choices, Scope, Services, Stage, end_hands_off, take_over};
use crate::moves::{self, Entry};
use crate::{TakeoverError, TakeoverResult, apps, gone};

/// Job that goes on with a Go, or takes something back. No payload: what there is to do is in the database.
pub const JOB_GO: &str = "takeover_go";

/// What a Go is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Only {
    Everything,
    Library(i64),
    Title(i64),
}

impl Only {
    fn library(self) -> Option<i64> {
        if let Self::Library(id) = self { Some(id) } else { None }
    }

    fn title(self) -> Option<i64> {
        if let Self::Title(id) = self { Some(id) } else { None }
    }
}

/// An old app that is in the way of a Go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InTheWay {
    pub source_id: i64,
    pub name: String,
    pub kind: String,
    /// False: it does not answer, and a person has to say whether it is off.
    pub answers: bool,
    /// So many titles of this Go it still looks after, and the names of some.
    pub titles: usize,
    pub some: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum Pressed {
    Begun {
        id: i64,
    },
    /// Nothing was begun.
    Refused {
        apps: Vec<InTheWay>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoView {
    pub id: i64,
    pub list_id: i64,
    /// The library or title it is for. None: everything.
    pub only_for: Option<String>,
    /// `going`, `paused`, `stopped` or `done`.
    pub state: String,
    /// The title it is at.
    pub step: Option<String>,
    pub why: Option<String>,
    /// The old apps it waits for, because they do not answer. Empty when it waits for none.
    pub waits_for_apps: Vec<InTheWay>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    /// How many titles are in which state.
    pub titles: BTreeMap<String, i64>,
    /// Files that have another name now.
    pub renamed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoTitle {
    pub id: i64,
    pub title_id: i64,
    pub title: String,
    /// `waits`, `moving`, `moved`, `free`, `done`, `held`, `backing`, `undoing`, `undone` or `left`.
    pub state: String,
    pub why: Option<String>,
    pub can_undo: bool,
}

/// What the web asks of a Go: needs only the database.
#[derive(Clone)]
pub struct Goes {
    db: Db,
}

/// A title is worked at, or will be, whatever the Go says.
const OPEN: &str = "('moving', 'moved', 'free', 'backing', 'undoing')";

impl Goes {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    /// Every Go, the newest first.
    pub fn all(&self) -> TakeoverResult<Vec<GoView>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, list_id, only_for, state, step, why, created_at, finished_at,
                    (SELECT count(*) FROM takeover_go_step s JOIN takeover_go_title t ON t.id = s.go_title_id
                      WHERE t.go_id = g.id AND s.kind = 'file' AND s.state = 'done'),
                    iif(state = 'going' AND why IS NOT NULL, waits_for, NULL)
               FROM takeover_go g ORDER BY id DESC",
        )?;
        let mut all = stmt
            .query_map([], |r| {
                Ok(GoView {
                    id: r.get(0)?,
                    list_id: r.get(1)?,
                    only_for: r.get(2)?,
                    state: r.get(3)?,
                    step: r.get(4)?,
                    why: r.get(5)?,
                    created_at: r.get(6)?,
                    finished_at: r.get(7)?,
                    titles: BTreeMap::new(),
                    renamed: r.get(8)?,
                    waits_for_apps: r
                        .get::<_, Option<String>>(9)?
                        .and_then(|apps| serde_json::from_str(&apps).ok())
                        .unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = conn.prepare("SELECT go_id, state, count(*) FROM takeover_go_title GROUP BY go_id, state")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            if let Some(go) = all.iter_mut().find(|go| go.id == id) {
                go.titles.insert(r.get(1)?, r.get(2)?);
            }
        }
        Ok(all)
    }

    pub fn get(&self, id: i64) -> TakeoverResult<GoView> {
        self.all()?.into_iter().find(|go| go.id == id).ok_or(TakeoverError::NotFound("The Go"))
    }

    /// The titles of a Go in its order; `state`: only those in it. `after`: the id of the last one that was shown.
    pub fn titles(&self, id: i64, state: Option<&str>, after: i64, limit: i64) -> TakeoverResult<Vec<GoTitle>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, title_id, title, state, why,
                    state IN ('free', 'done') AND before IS NOT NULL
                       AND id = (SELECT max(id) FROM takeover_go_title n WHERE n.title_id = t.title_id)
               FROM takeover_go_title t
              WHERE go_id = ?1 AND (?2 IS NULL OR state = ?2) AND id > ?3 ORDER BY id LIMIT ?4",
        )?;
        let titles = stmt
            .query_map(params![id, state, after, limit.clamp(1, 500)], |r| {
                Ok(GoTitle {
                    id: r.get(0)?,
                    title_id: r.get(1)?,
                    title: r.get(2)?,
                    state: r.get(3)?,
                    why: r.get(4)?,
                    can_undo: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(titles)
    }

    /// Let the title it is at be finished, and wait.
    pub fn pause(&self, id: i64) -> TakeoverResult<GoView> {
        let paused = self
            .db
            .write()
            .execute("UPDATE takeover_go SET state = 'paused', why = NULL WHERE id = ?1 AND state = 'going'", [id])?;
        if paused == 0 {
            return Err(TakeoverError::Invalid("It is not going on now.".into()));
        }
        self.get(id)
    }

    /// Let the title it is at be finished. The others stay as they are, and can be begun later with the same list.
    pub fn stop(&self, id: i64) -> TakeoverResult<GoView> {
        stop(&self.db, id, None)?;
        self.get(id)
    }

    /// Take back the moves and renames of a title, or of every title of a Go. The job does it. Returns how many.
    pub fn undo(&self, id: i64, title: Option<i64>) -> TakeoverResult<usize> {
        let go = self.get(id)?;
        if title.is_none() && matches!(go.state.as_str(), "going" | "paused") {
            return Err(TakeoverError::Invalid("Stop it first. Then all of it can be undone.".into()));
        }
        let busy: bool = self.db.read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM takeover_list WHERE state = 'making')
                 OR EXISTS (SELECT 1 FROM takeover_run WHERE state IN ('previewing', 'importing'))",
            [],
            |r| r.get(0),
        )?;
        if busy {
            return Err(TakeoverError::Invalid(
                "A list is being made, or an import is going on. Wait until it is over.".into(),
            ));
        }
        let many = self.db.write().execute(
            "UPDATE takeover_go_title SET state = 'undoing', why = NULL, changed_at = ?3
              WHERE go_id = ?1 AND (?2 IS NULL OR title_id = ?2) AND state IN ('free', 'done') AND before IS NOT NULL
                AND id = (SELECT max(id) FROM takeover_go_title n WHERE n.title_id = takeover_go_title.title_id)",
            params![id, title, now()],
        )?;
        if many == 0 {
            return Err(TakeoverError::Invalid("There is nothing to undo.".into()));
        }
        Ok(many)
    }
}

fn stop(db: &Db, id: i64, why: Option<&str>) -> TakeoverResult<()> {
    let mut conn = db.write();
    let tx = conn.transaction()?;
    let stopped = tx.execute(
        "UPDATE takeover_go SET state = 'stopped', step = NULL, why = ?2, finished_at = ?3
          WHERE id = ?1 AND state IN ('going', 'paused')",
        params![id, why, now()],
    )?;
    if stopped == 0 {
        return Err(TakeoverError::Invalid("It is over already.".into()));
    }
    tx.execute(
        "UPDATE takeover_go_title SET state = 'left', why = NULL, changed_at = ?2 WHERE go_id = ?1 AND state = 'waits'",
        [id, now()],
    )?;
    tx.commit()?;
    Ok(())
}

/// A moment at which a kill is tried. The numbers are those of docs/takeover.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Point {
    /// 2
    Noted,
    /// 3
    FolderMade,
    /// 4
    Renamed,
    /// 5
    Written,
    /// 6
    AllSteps,
    /// 7
    Moved,
    /// 8
    Ruled,
    /// 9
    Freed,
    /// 10
    AllFree,
    /// 11
    Asked,
    /// 12
    LastDone,
    /// 4a
    PartCopied,
    /// 4b
    Copied,
    /// 4c
    CopyNamed,
    /// 4d
    CopyWritten,
    /// 4e
    OldRemoved,
    /// Undo: the title is left alone again.
    HandsOffAgain,
    /// Undo: every file has its old name.
    AllBack,
}

/// Says whether to break off at a point. For tests.
pub type Hook = Arc<dyn Fn(Point) -> bool + Send + Sync>;
/// The free room on the disk of a folder.
pub type Room = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// Why a title does not go on.
enum Halt {
    /// It is held back, or not undone.
    Why(String),
    /// The whole Go has to wait.
    Pause(String),
    /// Somebody watches it.
    Watched,
    Error(TakeoverError),
}

impl<E: Into<TakeoverError>> From<E> for Halt {
    fn from(error: E) -> Self {
        Self::Error(error.into())
    }
}

impl From<Trouble> for Halt {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Why(why) => Self::Why(why),
            Trouble::NoRoom(why) => Self::Pause(why),
        }
    }
}

/// What Undo gives back.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Before {
    profile: Option<i64>,
    retention: Option<String>,
    /// Since when the title was left alone as a whole.
    whole: Option<i64>,
    /// Items that were left alone by themselves, and since when.
    items: Vec<(i64, i64)>,
    /// The newest request then.
    last_request: i64,
    /// Folders in the library that were made for it.
    made: Vec<String>,
    /// It is left alone again.
    undone: bool,
}

#[derive(Debug, Clone)]
struct Title {
    id: i64,
    go_id: i64,
    title_id: i64,
    library_id: Option<i64>,
    /// The library its files go into, when that is another one.
    into: Option<i64>,
    title: String,
    state: String,
    before: Option<Before>,
}

impl Title {
    fn libraries(&self) -> impl Iterator<Item = i64> {
        self.library_id.into_iter().chain(self.into)
    }
}

#[derive(Debug, Clone)]
struct Step {
    id: i64,
    /// The library `path` is in, and the one `becomes` is in. Mostly the same.
    library: i64,
    into: i64,
    folder: bool,
    path: String,
    becomes: String,
    copies: bool,
    size: i64,
    modified: i64,
    state: String,
}

/// The folders of the libraries a title is in and goes to.
type Roots = HashMap<i64, PathBuf>;

impl Step {
    /// Where the thing is before and after.
    fn old_path(&self, roots: &Roots) -> PathBuf {
        roots[&self.library].join(&self.path)
    }

    fn new_path(&self, roots: &Roots) -> PathBuf {
        roots[&self.into].join(&self.becomes)
    }
}

struct Current {
    id: i64,
    list_id: i64,
    state: String,
    off: Vec<i64>,
}

/// What a list was made with.
struct Made {
    apps: Vec<AppRead>,
    /// Where the app of a title is, and the title in it.
    of_title: HashMap<i64, (usize, usize)>,
    choices: Choices,
    rules: BTreeMap<String, (String, String)>,
}

impl Made {
    /// What the apps said of one title.
    fn apps_for(&self, title_id: i64) -> Vec<AppRead> {
        let Some((app, title)) = self.of_title.get(&title_id) else { return Vec::new() };
        let app = &self.apps[*app];
        vec![AppRead {
            id: app.id,
            kind: app.kind,
            name: app.name.clone(),
            rules: app.rules.clone(),
            titles: vec![app.titles[*title].clone()],
            let_go: Vec::new(),
        }]
    }
}

pub(crate) fn ids_of(title: &AppTitle) -> Ids {
    Ids { series: title.series, tmdb: title.tmdb, tvdb: title.tvdb, imdb: title.imdb.clone() }
}

fn sorted(off: &[i64]) -> BTreeSet<i64> {
    off.iter().copied().collect()
}

/// A press on a button, by the id the app gave it.
struct Press {
    id: String,
    what: String,
}

impl Press {
    fn new(id: Option<&str>, what: &serde_json::Value) -> TakeoverResult<Option<Self>> {
        let Some(id) = id else { return Ok(None) };
        if !(8..=100).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(TakeoverError::Invalid("The id of a press has 8 to 100 letters, digits or signs.".into()));
        }
        Ok(Some(Self { id: id.into(), what: what.to_string() }))
    }

    /// What it was answered before.
    fn answer(&self, conn: &Connection) -> TakeoverResult<Option<Pressed>> {
        let known: Option<(String, String)> = conn
            .query_row("SELECT what, answer FROM takeover_press WHERE id = ?1", [&self.id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        match known {
            Some((what, _)) if what != self.what => {
                Err(TakeoverError::Invalid("This id was used for another press. Each press has its own.".into()))
            }
            Some((_, answer)) => Ok(serde_json::from_str(&answer).ok()),
            None => Ok(None),
        }
    }

    fn note(&self, conn: &Connection, answer: &Pressed) -> TakeoverResult<()> {
        conn.execute(
            "INSERT INTO takeover_press (id, what, answer, at) VALUES (?1, ?2, ?3, ?4)",
            params![self.id, self.what, json!(answer).to_string(), now()],
        )?;
        Ok(())
    }
}

/// What is ahead when Go is pressed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ahead {
    pub titles: i64,
    /// Files that are deleted because of it, as it was chosen in the list. Not at once: see `deleted_when`.
    pub deleted: i64,
    pub deleted_bytes: i64,
    /// When they go, in words. None when none does.
    pub deleted_when: Option<String>,
    /// Titles that were held back with this same list.
    pub held: i64,
}

/// How a title stands to a list, in SQL: `waits`, `undone` or `over`. What was undone needs a new list: files may have
/// been replaced, fetched or passed over since this one looked at them.
pub(crate) fn now_of_title(title: &str, list: &str) -> String {
    format!(
        "CASE WHEN NOT EXISTS (SELECT 1 FROM hands_off_title h WHERE h.title_id = {title})
               AND NOT EXISTS (SELECT 1 FROM hands_off_item h JOIN item i ON i.id = h.item_id WHERE i.title_id = {title})
              THEN 'over'
              WHEN EXISTS (SELECT 1 FROM takeover_go_title u JOIN takeover_go g ON g.id = u.go_id
                            WHERE u.id = (SELECT max(id) FROM takeover_go_title WHERE title_id = {title})
                              AND g.list_id = {list} AND u.state IN ('undoing', 'undone'))
              THEN 'undone' ELSE 'waits' END"
    )
}

/// A title of a list: its id, its library, its name, and the library it goes into when that is another one.
pub(crate) type Listed = (i64, Option<i64>, String, Option<i64>);

/// The titles of a list that wait for their takeover and can have it with this list, in its order.
pub(crate) fn titles_for(conn: &Connection, list_id: i64, only: Only) -> TakeoverResult<Vec<Listed>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT n.title_id, n.library_id, n.title, n.into_library FROM takeover_list_title n JOIN title t ON t.id = n.title_id
           LEFT JOIN library l ON l.id = n.library_id
          WHERE n.list_id = ?1 AND (?2 IS NULL OR n.library_id = ?2) AND (?3 IS NULL OR n.title_id = ?3)
            AND {} = 'waits'
          ORDER BY lower(l.name), t.sort_name, t.id",
        now_of_title("n.title_id", "?1")
    ))?;
    let titles = stmt
        .query_map(params![list_id, only.library(), only.title()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(titles)
}

#[derive(Clone)]
pub struct Go {
    services: Arc<Services>,
    connections: Connections,
    hook: Option<Hook>,
    room: Room,
    /// One works at a time: the schedule and somebody who presses a button both make a job.
    working: Arc<AtomicBool>,
    /// Something was pressed while it worked.
    again: Arc<AtomicBool>,
    /// What is watched on Plex and Jellyfin, and when they were asked.
    elsewhere: Arc<Mutex<Option<Watched>>>,
}

/// When the media servers were asked, and the files that were watched there.
type Watched = (Instant, Vec<String>);

/// So long an answer of the media servers holds: a Go may have some titles in a second.
const ASK_WHO_WATCHES: Duration = Duration::from_secs(5);

/// It is at work as long as this is there.
struct AtWork(Arc<AtomicBool>);

impl Drop for AtWork {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Go {
    pub fn new(services: Services) -> Self {
        let connections = Connections::new(services.db.clone());
        Self {
            services: Arc::new(services),
            connections,
            hook: None,
            room: Arc::new(hands::room),
            working: Arc::default(),
            again: Arc::default(),
            elsewhere: Arc::default(),
        }
    }

    /// For tests: breaks off as a kill would, where `hook` says so.
    pub fn with_hook(mut self, hook: Hook) -> Self {
        self.hook = Some(hook);
        self
    }

    /// For tests: another measure of the free room.
    pub fn with_room(mut self, room: Room) -> Self {
        self.room = room;
        self
    }

    fn db(&self) -> &Db {
        &self.services.db
    }

    fn at(&self, point: Point) -> Result<(), Halt> {
        if self.hook.as_ref().is_some_and(|hook| hook(point)) { Err(TakeoverError::BrokenOff.into()) } else { Ok(()) }
    }

    // ----- pressing it ------------------------------------------------------------------------

    /// Begin to carry out a list. `off`: apps that do not answer, and of which the person says that they are off.
    pub async fn begin(&self, user: i64, list_id: i64, only: Only, off: &[i64]) -> TakeoverResult<Pressed> {
        self.begin_once(None, user, list_id, only, off).await
    }

    /// The same. With an id the press counts once, however often it comes: also after a start of the server.
    pub async fn begin_once(
        &self,
        press: Option<&str>,
        user: i64,
        list_id: i64,
        only: Only,
        off: &[i64],
    ) -> TakeoverResult<Pressed> {
        let press = Press::new(press, &json!(["go", list_id, only, sorted(off)]))?;
        self.once(&press, self.press_go(&press, user, list_id, only, off)).await
    }

    /// The answer a press had before, else what `press` comes to.
    async fn once(
        &self,
        press: &Option<Press>,
        what: impl Future<Output = TakeoverResult<Pressed>>,
    ) -> TakeoverResult<Pressed> {
        let Some(press) = press else { return what.await };
        if let Some(answer) = press.answer(&*self.db().read()?)? {
            return Ok(answer);
        }
        match what.await {
            // The same press came twice at the same time, and the other one was first.
            Err(error) => press.answer(&*self.db().read()?)?.ok_or(error),
            answer => answer,
        }
    }

    async fn press_go(
        &self,
        press: &Option<Press>,
        user: i64,
        list_id: i64,
        only: Only,
        off: &[i64],
    ) -> TakeoverResult<Pressed> {
        let list = crate::list::Lists::new(self.db().clone()).all()?.into_iter().find(|list| list.state == "ready");
        let list = list.filter(|list| list.id == list_id).ok_or_else(|| {
            TakeoverError::Invalid("There is a newer list, or this one is not ready. Look at the newest first.".into())
        })?;
        let summary = list.summary.filter(|summary| !summary.only_looking);
        let summary = summary.ok_or_else(|| TakeoverError::Invalid("Nothing waits for its takeover.".into()))?;
        let made = self.made(list_id)?;
        if let Some(what) = self.changed(&made)? {
            return Err(TakeoverError::Invalid(format!("{what} Make the list again, and look at it first.")));
        }
        let titles = self.titles_for(list_id, only)?;
        if titles.is_empty() {
            let undone: bool = self.db().read()?.query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM takeover_list_title n
                                     WHERE n.list_id = ?1 AND (?2 IS NULL OR n.library_id = ?2)
                                       AND (?3 IS NULL OR n.title_id = ?3) AND {} = 'undone')",
                    now_of_title("n.title_id", "?1")
                ),
                params![list_id, only.library(), only.title()],
                |r| r.get(0),
            )?;
            return Err(TakeoverError::Invalid(match undone {
                true => "It was undone since this list was made. Make the list again, and look at it first.".into(),
                false => "None of these titles waits for its takeover any more.".into(),
            }));
        }
        self.can_cross(list_id, &summary.folders, &titles)?;
        let apps = self.in_the_way(&titles.iter().map(|title| title.0).collect(), &made, off).await?;
        if !apps.is_empty() {
            return self.refuse(press, apps);
        }
        let only_for: Option<String> = match only {
            Only::Everything => None,
            Only::Library(id) => Some(self.services.catalog.library(id)?.name),
            Only::Title(_) => titles.first().map(|title| title.2.clone()),
        };
        let mut conn = self.db().write();
        let tx = conn.transaction()?;
        if let Some(answer) = press.as_ref().map(|press| press.answer(&tx)).transpose()?.flatten() {
            return Ok(answer);
        }
        let begun = tx.execute(
            &format!(
                "INSERT INTO takeover_go (list_id, user_id, only_for, off, state, created_at)
                 SELECT ?1, ?2, ?3, ?4, 'going', ?5
                  WHERE NOT EXISTS (SELECT 1 FROM takeover_go WHERE state IN ('going', 'paused'))
                    AND NOT EXISTS (SELECT 1 FROM takeover_go_title WHERE state IN {OPEN})
                    AND NOT EXISTS (SELECT 1 FROM takeover_run WHERE state IN ('previewing', 'importing'))
                    AND NOT EXISTS (SELECT 1 FROM takeover_list WHERE state = 'making')"
            ),
            params![list_id, user, only_for, json!(off).to_string(), now()],
        )?;
        if begun == 0 {
            return Err(TakeoverError::Invalid(
                "The takeover is going on already, or an import or a list is being made. Wait until that is over."
                    .into(),
            ));
        }
        let id = tx.last_insert_rowid();
        for (title_id, library_id, title, into) in &titles {
            tx.execute(
                "INSERT INTO takeover_go_title (go_id, title_id, library_id, title, state, changed_at, into_library)
                 VALUES (?1, ?2, ?3, ?4, 'waits', ?5, ?6)",
                params![id, title_id, library_id, title, now(), into],
            )?;
        }
        let pressed = Pressed::Begun { id };
        if let Some(press) = press {
            press.note(&tx, &pressed)?;
        }
        tx.commit()?;
        tracing::info!(go = id, ?only, by = user, "a takeover begins");
        Ok(pressed)
    }

    /// Whether the files of old folders can go into their libraries: nothing begins that would stop half way.
    fn can_cross(&self, list_id: i64, folders: &[into::OldFolder], titles: &[Listed]) -> TakeoverResult<()> {
        let goes: HashMap<i64, (i64, i64)> =
            titles.iter().filter_map(|(title, library, _, into)| Some((*title, ((*library)?, (*into)?)))).collect();
        for folder in folders.iter().filter(|folder| folder.how.as_deref() == Some("refused")) {
            if goes.values().any(|(from, _)| *from == folder.library_id) {
                let why = folder.why.as_deref().unwrap_or_default();
                return Err(TakeoverError::Invalid(format!(
                    "The files of {} cannot go into another library. {why} Make that possible, or choose that they stay, and make the list again.",
                    folder.library
                )));
            }
        }
        let libraries: HashMap<i64, PathBuf> = {
            let all = self.services.catalog.libraries()?;
            all.iter().map(|library| (library.id, self.services.catalog.library_path(library))).collect()
        };
        let copied: Vec<Copied> = {
            let conn = self.db().read()?;
            let mut stmt = conn.prepare(
                "SELECT title_id, path, size FROM takeover_list_step WHERE list_id = ?1 AND copies = 1 AND there = 0",
            )?;
            let steps = stmt
                .query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<(i64, String, i64)>>>()?;
            let of = |(title, path, size): (i64, String, i64)| {
                let (from, into) = goes.get(&title)?;
                Some(Copied { file: libraries.get(from)?.join(path), into: *into, size })
            };
            steps.into_iter().filter_map(of).collect()
        };
        match into::no_room(&into::copies(&self.services, &copied, &self.room)?) {
            Some(why) => Err(TakeoverError::Invalid(why)),
            None => Ok(()),
        }
    }

    /// An old app is in the way: nothing was begun.
    fn refuse(&self, press: &Option<Press>, apps: Vec<InTheWay>) -> TakeoverResult<Pressed> {
        let refused = Pressed::Refused { apps };
        let Some(press) = press else { return Ok(refused) };
        let mut conn = self.db().write();
        let tx = conn.transaction()?;
        if let Some(answer) = press.answer(&tx)? {
            return Ok(answer);
        }
        press.note(&tx, &refused)?;
        tx.commit()?;
        Ok(refused)
    }

    /// Go on after a pause, or after somebody said that an app it waits for is off. Asks the old apps again.
    pub async fn resume(&self, id: i64, off: &[i64]) -> TakeoverResult<Pressed> {
        self.resume_once(None, id, off).await
    }

    /// The same. With an id the press counts once, as with [`Self::begin_once`].
    pub async fn resume_once(&self, press: Option<&str>, id: i64, off: &[i64]) -> TakeoverResult<Pressed> {
        let press = Press::new(press, &json!(["on", id, sorted(off)]))?;
        self.once(&press, self.press_on(&press, id, off)).await
    }

    async fn press_on(&self, press: &Option<Press>, id: i64, off: &[i64]) -> TakeoverResult<Pressed> {
        let waits = |go: &Current| go.state == "paused" || (go.state == "going" && !off.is_empty());
        let go = self.current()?.filter(|go| go.id == id && waits(go));
        let go = go.ok_or_else(|| TakeoverError::Invalid("It does not wait to go on.".into()))?;
        let off: Vec<i64> = go.off.iter().chain(off).copied().collect::<BTreeSet<_>>().into_iter().collect();
        let apps = self.in_the_way(&self.waiting(id)?, &self.made(go.list_id)?, &off).await?;
        if !apps.is_empty() {
            return self.refuse(press, apps);
        }
        let mut conn = self.db().write();
        let tx = conn.transaction()?;
        if let Some(answer) = press.as_ref().map(|press| press.answer(&tx)).transpose()?.flatten() {
            return Ok(answer);
        }
        tx.execute(
            "UPDATE takeover_go SET state = 'going', why = NULL, off = ?2 WHERE id = ?1 AND state IN ('paused', 'going')",
            params![id, json!(off).to_string()],
        )?;
        let pressed = Pressed::Begun { id };
        if let Some(press) = press {
            press.note(&tx, &pressed)?;
        }
        tx.commit()?;
        Ok(pressed)
    }

    fn titles_for(&self, list_id: i64, only: Only) -> TakeoverResult<Vec<Listed>> {
        titles_for(&*self.db().read()?, list_id, only)
    }

    /// Titles of a Go whose files still have their old names.
    fn waiting(&self, id: i64) -> TakeoverResult<HashSet<i64>> {
        let conn = self.db().read()?;
        let mut stmt =
            conn.prepare("SELECT title_id FROM takeover_go_title WHERE go_id = ?1 AND state IN ('waits', 'moving')")?;
        Ok(stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// The apps that still look after one of `titles`, and those that do not answer.
    pub async fn in_the_way_of(&self, list_id: i64, only: Only, off: &[i64]) -> TakeoverResult<Vec<InTheWay>> {
        let titles = self.titles_for(list_id, only)?.iter().map(|title| title.0).collect();
        self.in_the_way(&titles, &self.made(list_id)?, off).await
    }

    /// What a Go would do now that the person must have seen: its titles, and what it deletes.
    pub fn ahead(&self, list_id: i64, only: Only) -> TakeoverResult<Ahead> {
        let mut ahead = Ahead::default();
        let titles = self.titles_for(list_id, only)?;
        let conn = self.db().read()?;
        for (title, ..) in titles {
            let (files, bytes): (i64, i64) = conn.query_row(
                "SELECT count(*), coalesce(sum(bytes), 0) FROM takeover_list_file
                  WHERE list_id = ?1 AND title_id = ?2 AND what = 'deleted'",
                [list_id, title],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let last: Option<String> = conn
                .query_row(
                    "SELECT t.state FROM takeover_go_title t JOIN takeover_go g ON g.id = t.go_id
                      WHERE g.list_id = ?1 AND t.title_id = ?2 ORDER BY t.id DESC LIMIT 1",
                    [list_id, title],
                    |r| r.get(0),
                )
                .optional()?;
            ahead.titles += 1;
            ahead.deleted += files;
            ahead.deleted_bytes += bytes;
            ahead.held += i64::from(last.as_deref() == Some("held"));
        }
        drop(conn);
        if ahead.deleted > 0 {
            ahead.deleted_when = Some(self.deleted_when(list_id, only)?);
        }
        Ok(ahead)
    }

    /// When the files go that a Go for these titles deletes.
    fn deleted_when(&self, list_id: i64, only: Only) -> TakeoverResult<String> {
        let (watched, by_season): (i64, bool) = self.db().read()?.query_row(
            "SELECT coalesce(sum(f.rule = 'jit'), 0), coalesce(max(l.by_season), 0)
               FROM takeover_list_file f JOIN title t ON t.id = f.title_id
               LEFT JOIN takeover_list_title n ON n.list_id = f.list_id AND n.title_id = f.title_id
               LEFT JOIN library l ON l.id = coalesce(n.into_library, t.library_id)
              WHERE f.list_id = ?1 AND f.what = 'deleted'
                AND (?2 IS NULL OR t.library_id = ?2) AND (?3 IS NULL OR t.id = ?3)",
            params![list_id, only.library(), only.title()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if watched == 0 {
            return Ok("They go a few minutes after their title is taken over, to make room.".into());
        }
        let after = match self.services.settings.get_int("jit.delete_delay_hours").max(0) {
            0 => "a few minutes".to_string(),
            hours if hours >= 48 && hours % 24 == 0 => format!("{} days", hours / 24),
            hours => crate::counted(hours as usize, "hour"),
        };
        let season = if by_season {
            " Where a library works a season at a time, a file stays until the whole season was watched."
        } else {
            ""
        };
        Ok(format!(
            "Not at once: everybody who asked for them has watched them, and each goes {after} after its title is taken over.{season}"
        ))
    }

    async fn in_the_way(&self, titles: &HashSet<i64>, made: &Made, off: &[i64]) -> TakeoverResult<Vec<InTheWay>> {
        let mut out = Vec::new();
        for source in self.connections.list()? {
            if !matches!(AppKind::parse(&source.kind), Some(AppKind::Sonarr | AppKind::Radarr)) {
                continue;
            }
            // What it had when the list was made. An app that was added since may have anything.
            let known = made.apps.iter().position(|app| app.id == source.id);
            let of_it = match known {
                Some(at) => titles.iter().filter(|id| made.of_title.get(id).is_some_and(|(app, _)| *app == at)).count(),
                None => titles.len(),
            };
            let (answers, watched_over) = match source.client()?.rules().await {
                Ok((_, all)) => {
                    let mut names = BTreeMap::new();
                    for title in all.iter().filter(|title| title.monitored) {
                        if let Some(id) = ar_sources::title_here(&self.services.catalog, &ids_of(title))?
                            && titles.contains(&id)
                        {
                            names.insert(title.name.clone(), id);
                        }
                    }
                    (true, names.into_keys().collect::<Vec<_>>())
                }
                Err(_) if off.contains(&source.id) || of_it == 0 => continue,
                Err(_) => (false, Vec::new()),
            };
            if answers && watched_over.is_empty() {
                continue;
            }
            out.push(InTheWay {
                source_id: source.id,
                name: source.name,
                kind: source.kind,
                answers,
                titles: if answers { watched_over.len() } else { of_it },
                some: watched_over.into_iter().take(5).collect(),
            });
        }
        Ok(out)
    }

    fn made(&self, list_id: i64) -> TakeoverResult<Made> {
        let (apps, rules, choices): (Option<String>, Option<String>, String) = self.db().read()?.query_row(
            "SELECT apps, rules, choices FROM takeover_list WHERE id = ?1",
            [list_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let read = |_| TakeoverError::Invalid("This list is from an older AlphaReign. Make a new one.".into());
        let apps: Vec<AppRead> = serde_json::from_str(&apps.unwrap_or_default()).map_err(read)?;
        let rules = serde_json::from_str(&rules.unwrap_or_default()).map_err(read)?;
        let choices = serde_json::from_str(&choices).map_err(read)?;
        let mut of_title = HashMap::new();
        for (at, app) in apps.iter().enumerate() {
            for (place, title) in app.titles.iter().enumerate() {
                if let Some(id) = ar_sources::title_here(&self.services.catalog, &ids_of(title))? {
                    // A title that two apps keep is the first one's, as in the list.
                    of_title.entry(id).or_insert((at, place));
                }
            }
        }
        Ok(Made { apps, of_title, choices, rules })
    }

    /// Which rule is another one than when the list was made.
    fn changed(&self, made: &Made) -> TakeoverResult<Option<String>> {
        Ok(apps::changed(&made.rules, &apps::standing(self.db(), &self.services.settings)?))
    }

    // ----- the work ---------------------------------------------------------------------------

    /// Compare what was open with the disk, and write down where the files are. At the start of the server, before
    /// anything else looks for files. Moves nothing.
    pub fn recover(&self) -> TakeoverResult<()> {
        for title in self.titles_in("('moving', 'backing', 'undoing')")? {
            let Ok(roots) = self.roots(&title)? else { continue };
            let back = title.state != "moving";
            let mut steps = self.steps(title.id)?;
            if back {
                steps.reverse();
            }
            let _names = self.services.lifecycle.hold_names();
            for step in &steps {
                // A copy is settled when its title goes on: until then the database has one of the two.
                match hands::stands(&step.old_path(&roots), &step.new_path(&roots)) {
                    Stands::New if !back || step.state != "undone" => self.write_path(step, false)?,
                    Stands::Old => self.write_path(step, true)?,
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// The work of the job. Returns what there is to say. All jobs of a server call it on the same `Go`.
    pub async fn work(&self) -> TakeoverResult<String> {
        loop {
            if self.working.swap(true, Ordering::SeqCst) {
                self.again.store(true, Ordering::SeqCst);
                return Ok("it is at work already".into());
            }
            let at_work = AtWork(self.working.clone());
            self.again.store(false, Ordering::SeqCst);
            let said = self.work_once().await?;
            drop(at_work);
            if !self.again.swap(false, Ordering::SeqCst) {
                return Ok(said);
            }
        }
    }

    /// What has to be taken back first, then the Go.
    async fn work_once(&self) -> TakeoverResult<String> {
        let go = self.clone();
        blocking(move || go.take_back()).await?;
        let Some(current) = self.current()? else { return Ok("nothing to do".into()) };
        let made = Arc::new(self.made(current.list_id)?);
        if current.state == "going" {
            let waiting = self.waiting(current.id)?;
            let in_the_way = match waiting.is_empty() {
                true => Vec::new(),
                false => self.in_the_way(&waiting, &made, &current.off).await?,
            };
            if let Some(app) = in_the_way.iter().find(|app| app.answers) {
                let why = format!(
                    "{} looks after {} of these titles again. Two apps would change the same files.",
                    app.name, app.titles
                );
                self.pause(current.id, &why)?;
                return Ok(why);
            }
            if let Some(app) = in_the_way.first() {
                // After a start of the whole computer the other app may need a while.
                let why =
                    format!("{} does not answer. It goes on when {0} does, or when you say that it is off.", app.name);
                self.say(current.id, None, Some(&why))?;
                self.db().write().execute(
                    "UPDATE takeover_go SET waits_for = ?2 WHERE id = ?1",
                    params![current.id, json!(in_the_way).to_string()],
                )?;
                return Ok(why);
            }
        }
        let go = self.clone();
        blocking(move || go.carry_out(current.id, &made)).await
    }

    fn current(&self) -> TakeoverResult<Option<Current>> {
        let row = self
            .db()
            .read()?
            .query_row(
                &format!(
                    "SELECT g.id, g.list_id, g.state, g.off FROM takeover_go g
                      WHERE g.state IN ('going', 'paused')
                         OR EXISTS (SELECT 1 FROM takeover_go_title t WHERE t.go_id = g.id AND t.state IN {OPEN})
                      ORDER BY g.state IN ('going', 'paused') DESC, g.id LIMIT 1"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?)),
            )
            .optional()?;
        Ok(row.map(|(id, list_id, state, off)| Current {
            id,
            list_id,
            state,
            off: serde_json::from_str(&off).unwrap_or_default(),
        }))
    }

    fn state(&self, go_id: i64) -> TakeoverResult<String> {
        Ok(self.db().read()?.query_row("SELECT state FROM takeover_go WHERE id = ?1", [go_id], |r| r.get(0))?)
    }

    fn titles_in(&self, states: &str) -> TakeoverResult<Vec<Title>> {
        let conn = self.db().read()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT id, go_id, title_id, library_id, title, state, before, into_library FROM takeover_go_title
              WHERE state IN {states} ORDER BY id"
        ))?;
        let titles = stmt
            .query_map([], |r| {
                Ok(Title {
                    id: r.get(0)?,
                    go_id: r.get(1)?,
                    title_id: r.get(2)?,
                    library_id: r.get(3)?,
                    into: r.get(7)?,
                    title: r.get(4)?,
                    state: r.get(5)?,
                    before: r.get::<_, Option<String>>(6)?.and_then(|before| serde_json::from_str(&before).ok()),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(titles)
    }

    fn of_go(&self, go_id: i64, states: &str) -> TakeoverResult<Vec<Title>> {
        Ok(self.titles_in(states)?.into_iter().filter(|title| title.go_id == go_id).collect())
    }

    fn steps(&self, go_title: i64) -> TakeoverResult<Vec<Step>> {
        let conn = self.db().read()?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, path, becomes, copies, size, modified, state, library_id, coalesce(into_library, library_id)
               FROM takeover_go_step
              WHERE go_title_id = ?1 ORDER BY id",
        )?;
        let steps = stmt
            .query_map([go_title], |r| {
                Ok(Step {
                    id: r.get(0)?,
                    library: r.get(8)?,
                    into: r.get(9)?,
                    folder: r.get::<_, String>(1)? == "folder",
                    path: r.get(2)?,
                    becomes: r.get(3)?,
                    copies: r.get(4)?,
                    size: r.get(5)?,
                    modified: r.get(6)?,
                    state: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(steps)
    }

    /// The folder of the library of a title, and of the one it goes into. Else why not: one is not there any more.
    fn roots(&self, title: &Title) -> TakeoverResult<Result<Roots, String>> {
        let all = self.services.catalog.libraries()?;
        let roots: Roots = title
            .libraries()
            .filter_map(|id| all.iter().find(|library| library.id == id))
            .map(|library| (library.id, self.services.catalog.library_path(library)))
            .collect();
        let there = title.library_id.is_some() && title.libraries().all(|id| roots.contains_key(&id));
        Ok(if there { Ok(roots) } else { Err("Its library is not there any more.".into()) })
    }

    fn set(&self, title: &Title, state: &str, why: Option<&str>) -> TakeoverResult<()> {
        self.db().write_through(|tx| {
            tx.execute(
                "UPDATE takeover_go_title SET state = ?2, why = ?3, changed_at = ?4 WHERE id = ?1",
                params![title.id, state, why, now()],
            )
        })?;
        Ok(())
    }

    fn say(&self, go_id: i64, step: Option<&str>, why: Option<&str>) -> TakeoverResult<()> {
        self.db().write().execute(
            "UPDATE takeover_go SET step = ?2, why = ?3, waits_for = NULL WHERE id = ?1",
            params![go_id, step, why],
        )?;
        Ok(())
    }

    fn pause(&self, go_id: i64, why: &str) -> TakeoverResult<()> {
        self.db().write().execute(
            "UPDATE takeover_go SET state = 'paused', step = NULL, why = ?2 WHERE id = ?1 AND state = 'going'",
            params![go_id, why],
        )?;
        Ok(())
    }

    /// Titles in which something went wrong, and those that somebody wants undone.
    fn take_back(&self) -> TakeoverResult<()> {
        let mut changed = BTreeSet::new();
        // The last that was moved first: two titles may have passed a folder on.
        for title in self.titles_in("('backing', 'undoing')")?.into_iter().rev() {
            let result = if title.state == "backing" { self.back(&title) } else { self.undo(&title) };
            match result {
                Ok(()) => {
                    let (library, into) = self.libraries_of(title.id)?;
                    changed.extend(library.into_iter().chain(into));
                }
                Err(Halt::Why(why)) if title.state == "backing" => self.set(&title, "held", Some(&why))?,
                Err(Halt::Why(why)) => {
                    // What it asks for may still be open.
                    let over = matches!(self.state(title.go_id)?.as_str(), "done" | "stopped");
                    self.set(
                        &title,
                        if over { "done" } else { "free" },
                        Some(&format!("It could not be undone. {why}")),
                    )?;
                }
                // Later: the job comes again.
                Err(Halt::Watched) => {
                    self.set(&title, &title.state, Some("Somebody is watching it. It is tried again."))?
                }
                Err(Halt::Pause(why)) => self.set(&title, &title.state, Some(&format!("{why} It is tried again.")))?,
                Err(Halt::Error(error)) => return Err(error),
            }
        }
        self.look_again(changed)
    }

    /// The libraries of a title of a Go as they are now: one that had gone has come back.
    fn libraries_of(&self, go_title: i64) -> TakeoverResult<(Option<i64>, Option<i64>)> {
        Ok(self.db().read()?.query_row(
            "SELECT library_id, into_library FROM takeover_go_title WHERE id = ?1",
            [go_title],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    /// The libraries of old folders whose files are all in others now.
    fn empty_libraries(&self, go_id: i64) -> TakeoverResult<()> {
        for section in gone::remove_empty(&self.services, go_id)? {
            let about = json!({"libraryId": null, "serverId": section.server, "serverKey": section.key});
            self.services.jobs.enqueue_unique(JOB_LIBRARY_CHANGED, about, 5)?;
        }
        Ok(())
    }

    /// The library of an old folder that went is there again, with its folder. Returns its id.
    fn bring_back(&self, id: i64) -> Result<i64, Halt> {
        let library = gone::bring_back(self.db(), id)?
            .ok_or_else(|| Halt::Why("The library of the old folder is not there any more.".into()))?;
        let root = self.services.catalog.library_path(&self.services.catalog.library(library)?);
        std::fs::create_dir_all(&root)
            .map_err(|error| Halt::Why(format!("The folder {} could not be made: {error}.", root.display())))?;
        Ok(library)
    }

    /// Ask the media servers to look at these libraries again.
    fn look_again(&self, libraries: BTreeSet<i64>) -> TakeoverResult<()> {
        for library in libraries {
            self.services.jobs.enqueue_unique(JOB_LIBRARY_CHANGED, json!({"libraryId": library}), 5)?;
        }
        Ok(())
    }

    fn carry_out(&self, go_id: i64, made: &Made) -> TakeoverResult<String> {
        let mut changed = BTreeSet::new();
        let mut watched = 0;
        for title in self.of_go(go_id, "('moving', 'moved', 'waits')")? {
            // The one it was at when it was broken off is finished in any case.
            if title.state == "waits" && self.state(go_id)? != "going" {
                break;
            }
            // Somebody wants another one back meanwhile.
            self.take_back()?;
            self.say(go_id, Some(&title.title), None)?;
            match self.move_title(&title, made) {
                Ok(moved) => changed.extend(title.libraries().filter(|_| moved)),
                Err(Halt::Why(why)) => self.hold_back(&title, &why)?,
                // Nobody waits for room or for a disk any more.
                Err(Halt::Pause(why)) if self.state(go_id)? == "stopped" => self.hold_back(&title, &why)?,
                Err(Halt::Watched) => {
                    watched += 1;
                    self.set(&title, "waits", Some("Somebody is watching it. It is tried again in a few minutes."))?;
                }
                Err(Halt::Pause(why)) => {
                    self.pause(go_id, &why)?;
                    break;
                }
                Err(Halt::Error(error)) => return Err(error),
            }
        }
        let broken = |halt: Halt| match halt {
            Halt::Error(error) => error,
            Halt::Why(why) | Halt::Pause(why) => TakeoverError::Stopped(why),
            Halt::Watched => TakeoverError::Stopped("Somebody is watching it.".into()),
        };
        self.look_again(changed)?;
        let state = self.state(go_id)?;
        if state == "paused" {
            self.db().write().execute("UPDATE takeover_go SET step = NULL WHERE id = ?1", [go_id])?;
            return Ok("it is paused".into());
        }
        // Every title that can move has moved. Now what the apps waited for.
        self.at(Point::AllFree).map_err(broken)?;
        for title in self.of_go(go_id, "('free')")? {
            if self.state(go_id)? == "paused" {
                return Ok("it is paused".into());
            }
            self.take_back()?;
            let still: String =
                self.db()
                    .read()?
                    .query_row("SELECT state FROM takeover_go_title WHERE id = ?1", [title.id], |r| r.get(0))?;
            if still != "free" {
                continue;
            }
            self.say(go_id, Some(&title.title), None)?;
            self.ask(&title, made).map_err(broken)?;
        }
        if watched > 0 {
            self.say(go_id, None, Some("Somebody is watching a title that waits for its turn."))?;
            return Ok(format!("{watched} titles are being watched"));
        }
        self.at(Point::LastDone).map_err(broken)?;
        // A kill may have come before it was asked above.
        let libraries: BTreeSet<i64> = {
            let conn = self.db().read()?;
            let mut stmt = conn.prepare(
                "SELECT s.library_id FROM takeover_go_step s JOIN takeover_go_title t ON t.id = s.go_title_id
                  WHERE t.go_id = ?1 AND s.state = 'done'
                 UNION SELECT s.into_library FROM takeover_go_step s JOIN takeover_go_title t ON t.id = s.go_title_id
                  WHERE t.go_id = ?1 AND s.state = 'done' AND s.into_library IS NOT NULL",
            )?;
            stmt.query_map([go_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        self.look_again(libraries)?;
        self.empty_libraries(go_id)?;
        self.db().write().execute(
            "UPDATE takeover_go SET state = iif(state = 'going', 'done', state), step = NULL,
                    why = iif(state = 'going', NULL, why), finished_at = coalesce(finished_at, ?2) WHERE id = ?1",
            [go_id, now()],
        )?;
        Ok("it is through".into())
    }

    /// A title does not go on. What was done of it is taken back at once.
    fn hold_back(&self, title: &Title, why: &str) -> TakeoverResult<()> {
        if self.steps(title.id)?.is_empty() {
            return self.set(title, "held", Some(why));
        }
        self.set(title, "backing", Some(why))?;
        let Some(title) = self.titles_in("('backing')")?.into_iter().find(|now| now.id == title.id) else {
            return Ok(());
        };
        match self.back(&title) {
            // Else the job takes it back later.
            Ok(()) | Err(Halt::Watched | Halt::Pause(_)) => Ok(()),
            Err(Halt::Why(more)) => self.set(&title, "held", Some(&format!("{why} {more}"))),
            Err(Halt::Error(error)) => Err(error),
        }
    }

    /// One title, from wherever it is. Returns whether its files have other names now.
    fn move_title(&self, title: &Title, made: &Made) -> Result<bool, Halt> {
        let mut title = title.clone();
        if title.state == "waits" {
            if !self.prepare(&mut title, made)? {
                return Ok(false);
            }
            self.at(Point::Noted)?;
        }
        if title.state == "moving" {
            self.forwards(&mut title)?;
        }
        // Its rules, and then AlphaReign looks after it.
        let scope = Scope::of_title(self.db(), title.title_id)?;
        let user = self.user_of(title.go_id)?;
        let apps = made.apps_for(title.title_id);
        let over = take_over(&self.services, &scope, &apps, &made.choices, user, Stage::Rules)?;
        self.at(Point::Ruled)?;
        end_hands_off(&self.services, &scope, &over.stay)?;
        self.at(Point::Freed)?;
        self.set(&title, "free", None)?;
        Ok(!self.steps(title.id)?.is_empty())
    }

    fn user_of(&self, go_id: i64) -> TakeoverResult<i64> {
        let user: Option<i64> = self.db().read()?.query_row(
            "SELECT coalesce(l.user_id, g.user_id) FROM takeover_go g JOIN takeover_list l ON l.id = g.list_id WHERE g.id = ?1",
            [go_id],
            |r| r.get(0),
        )?;
        user.ok_or(TakeoverError::NotFound("The person who made the list"))
    }

    /// Whether the title is as the list saw it; then its steps are written down. False when there is nothing to do.
    fn prepare(&self, title: &mut Title, made: &Made) -> Result<bool, Halt> {
        if let Some(what) = self.changed(made)? {
            let why = format!("{what} The list does not hold any more. Make it again, and look at it first.");
            stop(self.db(), title.go_id, Some(&why))?;
            return Ok(false);
        }
        let scope = Scope::of_title(self.db(), title.title_id)?;
        let now_here: Option<(Option<i64>, Option<i64>, Option<String>)> = self
            .db()
            .read()?
            .query_row(
                "SELECT library_id, quality_profile_id, retention FROM title WHERE id = ?1",
                [title.title_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((library_id, profile, retention)) = now_here else {
            return Err(Halt::Why("The title is not in AlphaReign any more.".into()));
        };
        if scope.items.is_empty() && scope.titles.is_empty() {
            self.set(title, "done", Some("It was not left alone any more."))?;
            return Ok(false);
        }
        if library_id != title.library_id {
            return Err(Halt::Why("The title is in another library now.".into()));
        }
        let mut before = Before { profile, retention, ..Default::default() };
        {
            let conn = self.db().read()?;
            before.whole = conn
                .query_row("SELECT at FROM hands_off_title WHERE title_id = ?1", [title.title_id], |r| r.get(0))
                .optional()?;
            let mut stmt = conn.prepare(
                "SELECT h.item_id, h.at FROM hands_off_item h JOIN item i ON i.id = h.item_id WHERE i.title_id = ?1",
            )?;
            before.items =
                stmt.query_map([title.title_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            before.last_request = conn.query_row("SELECT coalesce(max(id), 0) FROM request", [], |r| r.get(0))?;
        }
        let (folders, entries, steps) = self.listed(title)?;
        // When the list could not read its folders it has no entries, and that is a difference too.
        let has_files: bool = self.db().read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM media_file f JOIN item i ON i.id = f.item_id
                             WHERE i.title_id = ?1 AND f.deleted_at IS NULL)",
            [title.title_id],
            |r| r.get(0),
        )?;
        if has_files || !entries.is_empty() {
            let roots = self.roots(title)?.map_err(Halt::Why)?;
            self.reachable(title, &roots, &[])?;
            self.nobody_watches(title.title_id)?;
            let library = title.library_id.unwrap_or(0);
            let (root, into_root) = (&roots[&library], &roots[&title.into.unwrap_or(library)]);
            match moves::now_of(self.db(), root, title.title_id, library, &folders)? {
                Ok(is) => {
                    // Files of a title that AlphaReign looked after before are not the list's matter.
                    let known: HashSet<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
                    let whole = before.whole.is_some();
                    let videos: HashSet<&str> =
                        entries.iter().filter(|entry| entry.video).map(|entry| entry.path.as_str()).collect();
                    let in_its_own =
                        |path: &str| path.split_once('/').is_some_and(|(top, _)| folders.iter().any(|f| f == top));
                    let is: Vec<Entry> = is
                        .into_iter()
                        .filter(|e| whole || known.contains(e.path.as_str()) || in_its_own(&e.path))
                        .map(|e| Entry { video: if whole { e.video } else { videos.contains(e.path.as_str()) }, ..e })
                        .collect();
                    if let Some(what) = moves::difference(&entries, &is) {
                        return Err(Halt::Why(format!("It is not as the list saw it: {what}")));
                    }
                }
                Err(why) => return Err(Halt::Why(why)),
            }
            let target = steps.iter().find(|step| step.copies).map(|step| into_root.join(&step.becomes));
            let files: Vec<(PathBuf, i64)> =
                steps.iter().filter(|step| step.copies).map(|step| (root.join(&step.path), step.size)).collect();
            let onto = title.into.and_then(|_| moves::disk_in(into_root));
            let copied = into::needs(files.iter().map(|(file, size)| (file.as_path(), *size)), onto);
            if copied > 0 {
                let taken = self.services.lifecycle.room_spoken_for(None).map_err(TakeoverError::from)?;
                let free = target.as_deref().and_then(Path::parent).and_then(|folder| (self.room)(folder));
                if free.is_some_and(|free| free < taken.saturating_add(copied as u64)) {
                    return Err(Halt::Pause(format!(
                        "The disk has too little room for the copy of {}. Make some, and go on.",
                        title.title
                    )));
                }
            }
        }
        let library = title.library_id.unwrap_or(0);
        let into = title.into;
        self.db().write_through(|tx| {
            tx.execute(
                "UPDATE takeover_go_title SET state = 'moving', why = NULL, before = ?2, changed_at = ?3 WHERE id = ?1",
                params![title.id, serde_json::to_string(&before).unwrap_or_default(), now()],
            )?;
            let mut stmt = tx.prepare(
                "INSERT INTO takeover_go_step (go_title_id, library_id, kind, path, becomes, copies, size, modified, into_library)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for s in &steps {
                let kind = if s.folder { "folder" } else { "file" };
                let (library, into) = if s.there { (into.unwrap_or(library), None) } else { (library, into) };
                stmt.execute(params![
                    title.id, library, kind, s.path, s.becomes, s.copies, s.size, s.modified, into
                ])?;
            }
            Ok(())
        })?;
        title.state = "moving".into();
        title.before = Some(before);
        Ok(true)
    }

    /// The disks of its libraries are there. `steps`: what was begun.
    fn reachable(&self, title: &Title, roots: &Roots, steps: &[Step]) -> Result<(), Halt> {
        for id in title.libraries() {
            let root = &roots[&id];
            let mut entries = std::fs::read_dir(root);
            if entries.as_mut().is_ok_and(|entries| entries.next().is_some()) {
                continue;
            }
            // An empty one is right when files go from one library into another: none has come yet, or all have gone.
            if entries.is_ok() && title.into.is_some() {
                let has: bool = self.db().read()?.query_row(
                    "SELECT EXISTS (SELECT 1 FROM media_file WHERE library_id = ?1 AND deleted_at IS NULL)",
                    [id],
                    |r| r.get(0),
                )?;
                // The last one may have gone just now, and the database not know it yet.
                let gone = |step: &Step| match id == step.library {
                    true => hands::stands(&step.old_path(roots), &step.new_path(roots)) == Stands::New,
                    false => hands::stands(&step.old_path(roots), &step.new_path(roots)) == Stands::Old,
                };
                if !has || steps.iter().any(gone) {
                    continue;
                }
            }
            let name = self.services.catalog.library(id).map(|library| library.name).unwrap_or_default();
            return Err(Halt::Pause(format!(
                "The folder of the library {name} is not there, or is empty. Is its disk connected?"
            )));
        }
        Ok(())
    }

    fn nobody_watches(&self, title_id: i64) -> Result<(), Halt> {
        let items: Vec<i64> = {
            let conn = self.db().read()?;
            let mut stmt = conn.prepare("SELECT id FROM item WHERE title_id = ?1")?;
            stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        if items.iter().any(|item| self.services.lifecycle.is_item_active(*item)) {
            return Err(Halt::Watched);
        }
        let playing = self.playing_elsewhere();
        if playing.is_empty() {
            return Ok(());
        }
        let files: Vec<String> = {
            let conn = self.db().read()?;
            let mut stmt = conn.prepare(
                "SELECT l.folder || '/' || f.path FROM media_file f JOIN item i ON i.id = f.item_id
                   JOIN library l ON l.id = f.library_id WHERE i.title_id = ?1 AND f.deleted_at IS NULL",
            )?;
            stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        // A server may see the same folder under another path.
        let end = |path: &str| {
            let mut parts = path.rsplit(['/', '\\']).map(str::to_lowercase);
            (parts.next(), parts.next())
        };
        let playing: HashSet<_> = playing.iter().map(|path| end(path)).collect();
        if files.iter().any(|path| playing.contains(&end(path))) { Err(Halt::Watched) } else { Ok(()) }
    }

    /// The files that are watched on Plex and Jellyfin. A move would end that there, and lose where the person is.
    fn playing_elsewhere(&self) -> Vec<String> {
        let mut known = self.elsewhere.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((_, playing)) = known.as_ref().filter(|(at, _)| at.elapsed() < ASK_WHO_WATCHES) {
            return playing.clone();
        }
        let servers = MediaServers::new(self.db().clone(), self.services.lifecycle.clone());
        let playing = match tokio::runtime::Handle::try_current() {
            Ok(runtime) => runtime.block_on(servers.playing()).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        *known = Some((Instant::now(), playing.clone()));
        playing
    }

    /// What the list wrote down for a title: its folders, what lies in them, and the steps.
    fn listed(&self, title: &Title) -> TakeoverResult<(Vec<String>, Vec<Entry>, Vec<moves::Step>)> {
        let conn = self.db().read()?;
        let list: i64 = conn.query_row("SELECT list_id FROM takeover_go WHERE id = ?1", [title.go_id], |r| r.get(0))?;
        let of = [list, title.title_id];
        let folders: String =
            conn.query_row("SELECT folders FROM takeover_list_title WHERE list_id = ?1 AND title_id = ?2", of, |r| {
                r.get(0)
            })?;
        let entries = conn
            .prepare(
                "SELECT path, becomes, size, modified, video FROM takeover_list_entry
                  WHERE list_id = ?1 AND title_id = ?2 ORDER BY id",
            )?
            .query_map(of, |r| {
                Ok(Entry {
                    path: r.get(0)?,
                    becomes: r.get(1)?,
                    size: r.get(2)?,
                    modified: r.get(3)?,
                    video: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let steps = conn
            .prepare(
                "SELECT kind, path, becomes, copies, size, modified, there FROM takeover_list_step
                  WHERE list_id = ?1 AND title_id = ?2 ORDER BY id",
            )?
            .query_map(of, |r| {
                Ok(moves::Step {
                    folder: r.get::<_, String>(0)? == "folder",
                    path: r.get(1)?,
                    becomes: r.get(2)?,
                    copies: r.get(3)?,
                    size: r.get(4)?,
                    modified: r.get(5)?,
                    there: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok((serde_json::from_str(&folders).unwrap_or_default(), entries, steps))
    }

    // ----- on the disk ------------------------------------------------------------------------

    /// Every step of a title. Each one that is done already is only noted, so this can begin anywhere.
    fn forwards(&self, title: &mut Title) -> Result<(), Halt> {
        let steps = self.steps(title.id)?;
        if !steps.is_empty() {
            let roots = self.roots(title)?.map_err(Halt::Why)?;
            self.reachable(title, &roots, &steps)?;
            for step in &steps {
                self.forward(title, &roots, step)?;
            }
            self.at(Point::AllSteps)?;
            let (_, entries, _) = self.listed(title)?;
            let library = title.library_id.unwrap_or(0);
            if let Some(path) = moves::lost(&roots[&library], &roots[&title.into.unwrap_or(library)], &entries) {
                return Err(Halt::Why(format!("{path} was changed while the files got their names.")));
            }
            self.tidy(&roots, &steps, false);
        }
        // From here on it is a title of the other library, whose rules it gets next.
        self.db().write_through(|tx| {
            if let (Some(from), Some(into)) = (title.library_id, title.into) {
                change_library(tx, title.title_id, from, into)?;
            }
            tx.execute(
                "UPDATE takeover_go_title SET state = 'moved', why = NULL, changed_at = ?2 WHERE id = ?1",
                [title.id, now()],
            )
        })?;
        title.state = "moved".into();
        self.at(Point::Moved)
    }

    /// The folders that the files left, when nothing is in them any more; and everything is written to the disk.
    fn tidy(&self, roots: &Roots, steps: &[Step], back: bool) {
        let folder = |path: PathBuf| path.parent().map(Path::to_path_buf).unwrap_or(path);
        for step in steps.iter().filter(|step| !step.folder) {
            let (left, root) =
                if back { (step.new_path(roots), step.into) } else { (step.old_path(roots), step.library) };
            hands::remove_if_empty(&roots[&root], &folder(left));
        }
        let mut folders: BTreeSet<PathBuf> = BTreeSet::new();
        for step in steps {
            folders.extend([folder(step.old_path(roots)), folder(step.new_path(roots))]);
        }
        folders.iter().filter(|folder| folder.is_dir()).for_each(|folder| hands::flush_folder(folder));
    }

    /// Where a file or folder is, in the database. `back`: under its old name.
    fn write_path(&self, step: &Step, back: bool) -> TakeoverResult<()> {
        // A step forwards that is not done yet is simply open.
        let state = match back {
            true if step.state == "open" => "open",
            true => "undone",
            false => "done",
        };
        self.write_path_as(step, back, state)
    }

    fn write_path_as(&self, step: &Step, back: bool, state: &str) -> TakeoverResult<()> {
        let (old, new) = ((step.library, &step.path), (step.into, &step.becomes));
        let ((library, from), (into, to)) = if back { (new, old) } else { (old, new) };
        let mut conn = self.db().write();
        let tx = conn.transaction()?;
        if step.folder {
            // The folder is the title's own, so every file in it is meant. "0" comes right after "/".
            tx.execute(
                "UPDATE media_file SET path = ?1 || substr(path, length(?3) + 1), library_id = ?5
                  WHERE library_id = ?2 AND deleted_at IS NULL AND path >= ?3 AND path < ?4",
                params![format!("{to}/"), library, format!("{from}/"), format!("{from}0"), into],
            )?;
        } else {
            // A file of two episodes has a row for each.
            tx.execute(
                "UPDATE media_file SET path = ?1, library_id = ?4
                  WHERE library_id = ?2 AND deleted_at IS NULL AND path = ?3",
                params![to, library, from, into],
            )?;
        }
        tx.execute("UPDATE takeover_go_step SET state = ?2 WHERE id = ?1", params![step.id, state])?;
        tx.commit()?;
        Ok(())
    }

    fn note(&self, step: &Step, state: &str) -> TakeoverResult<()> {
        self.db().write_through(|tx| {
            tx.execute("UPDATE takeover_go_step SET state = ?2 WHERE id = ?1", params![step.id, state])
        })?;
        Ok(())
    }

    /// Make the folder for a file, and remember which ones were made.
    fn folder_for(&self, title: &mut Title, root: &Path, path: &str, like: &Path) -> Result<(), Halt> {
        let folder = root.join(path);
        let (Some(folder), Some(like)) = (folder.parent(), like.parent()) else { return Ok(()) };
        if folder.is_dir() {
            return Ok(());
        }
        // First what will be made, so that none is forgotten.
        let lacks: Vec<String> = folder
            .ancestors()
            .take_while(|folder| !folder.exists())
            .filter_map(|folder| folder.strip_prefix(root).ok())
            .map(|folder| folder.to_string_lossy().into_owned())
            .collect();
        if let Some(before) = &mut title.before
            && !lacks.is_empty()
        {
            before.made.extend(lacks);
            self.keep(title)?;
        }
        hands::make_folder(folder, like)?;
        self.at(Point::FolderMade)
    }

    fn keep(&self, title: &Title) -> TakeoverResult<()> {
        let before = title.before.as_ref().map(|before| serde_json::to_string(before).unwrap_or_default());
        self.db().write_through(|tx| {
            tx.execute("UPDATE takeover_go_title SET before = ?2 WHERE id = ?1", params![title.id, before])
        })?;
        Ok(())
    }

    fn forward(&self, title: &mut Title, roots: &Roots, step: &Step) -> Result<(), Halt> {
        let (old, new) = (step.old_path(roots), step.new_path(roots));
        match hands::stands(&old, &new) {
            Stands::Nowhere => return Err(Halt::Why(format!("{} is not there any more.", step.path))),
            Stands::New => {
                if !step.folder && !hands::is_it(&new, step.size, step.modified) {
                    return Err(Halt::Why(format!("{} is another file than the one that was meant.", step.becomes)));
                }
                if step.state != "done" {
                    self.write_path(step, false)?;
                    self.at(Point::Written)?;
                }
                return Ok(());
            }
            Stands::Both if step.folder || !matches!(step.state.as_str(), "copied" | "named") => {
                return Err(Halt::Why(format!("The name {} is taken.", step.becomes)));
            }
            Stands::Both => return self.second_half(step, &old, &new, false),
            Stands::Old => {}
        }
        if !step.folder && !hands::is_it(&old, step.size, step.modified) {
            return Err(Halt::Why(format!("{} was changed.", step.path)));
        }
        self.folder_for(title, &roots[&step.into], &step.becomes, &old)?;
        if !step.copies {
            let _names = self.services.lifecycle.hold_names();
            if hands::rename(&old, &new)? {
                self.at(Point::Renamed)?;
                self.write_path(step, false)?;
                self.at(Point::Written)?;
                return Ok(());
            }
            if step.folder {
                return Err(Halt::Why(format!("The folder {} is on another disk than its library.", step.path)));
            }
        }
        self.over(step, &old, &new, false)
    }

    /// Bring a file to another disk: a copy that is compared, and only then the file goes.
    fn over(&self, step: &Step, from: &Path, to: &Path, back: bool) -> Result<(), Halt> {
        let folder = to.parent().unwrap_or(to);
        let hidden = folder.join(format!(".alphareign-moving-{}", step.id));
        match std::fs::remove_file(&hidden) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(Halt::Why(format!("A part of a copy could not be removed: {error}")));
            }
            _ => {}
        }
        let broken = std::cell::Cell::new(false);
        let part = || {
            broken.set(broken.get() || self.at(Point::PartCopied).is_err());
            broken.get()
        };
        let room = self.services.lifecycle.room_for_file(&hidden, step.size.max(0) as u64);
        let copied = hands::copy(from, &hidden, &part);
        drop(room);
        if broken.get() {
            return Err(TakeoverError::BrokenOff.into());
        }
        copied?;
        self.at(Point::Copied)?;
        // From here on a file under both names is this copy.
        self.note(step, "copied")?;
        let named = {
            let _names = self.services.lifecycle.hold_names();
            hands::rename(&hidden, to)
        };
        if let Err(trouble) = named {
            let _ = std::fs::remove_file(&hidden);
            self.note(step, if back { "done" } else { "open" })?;
            return Err(trouble.into());
        }
        hands::flush_folder(folder);
        self.at(Point::CopyNamed)?;
        self.second_half(step, from, to, back)
    }

    /// The copy has its name. The database gets to know it, and the file it was made of goes.
    fn second_half(&self, step: &Step, from: &Path, to: &Path, back: bool) -> Result<(), Halt> {
        match hands::same_bytes(from, to) {
            Ok(true) => {}
            Ok(false) => {
                return Err(Halt::Why(format!("Two files that should be the same are not: {}.", step.becomes)));
            }
            Err(error) => return Err(Halt::Why(format!("{} could not be compared: {error}", step.becomes))),
        }
        let old = if back { &step.becomes } else { &step.path };
        {
            let _names = self.services.lifecycle.hold_names();
            self.write_path_as(step, back, "named")?;
        }
        // The next write is on the disk before the file goes.
        self.note(step, "named")?;
        self.at(Point::CopyWritten)?;
        std::fs::remove_file(from)
            .map_err(|error| Halt::Why(format!("{old} is copied, and could not be removed: {error}")))?;
        self.at(Point::OldRemoved)?;
        self.note(step, if back { "undone" } else { "done" })?;
        Ok(())
    }

    /// Give the files of a title their old names, from the last step to the first. Returns what had to be passed over.
    fn backwards(&self, title: &Title, roots: &Roots) -> Result<Vec<String>, Halt> {
        let mut steps = self.steps(title.id)?;
        steps.reverse();
        // Folders that were made for it, the deepest first, as far as nothing is in them.
        let mut made = title.before.as_ref().map(|before| before.made.clone()).unwrap_or_default();
        made.sort_by_key(|folder| std::cmp::Reverse(folder.len()));
        let made_in = title.into.or(title.library_id).and_then(|id| roots.get(&id));
        let remove_made =
            || made.iter().for_each(|folder| drop(made_in.map(|root| std::fs::remove_dir(root.join(folder)))));
        let mut passed = Vec::new();
        for step in &steps {
            let (old, new) = (step.old_path(roots), step.new_path(roots));
            let hidden = [&old, &new].map(|path| path.with_file_name(format!(".alphareign-moving-{}", step.id)));
            match hands::stands(&old, &new) {
                Stands::Old => {
                    hidden.iter().for_each(|hidden| drop(std::fs::remove_file(hidden)));
                    if step.state != "undone" {
                        self.write_path(step, true)?;
                    }
                }
                // A copy that was under way, in whichever direction: the old place is the one that holds.
                Stands::Both if !step.folder && matches!(step.state.as_str(), "copied" | "named") => {
                    if !hands::same_bytes(&old, &new).unwrap_or(false) {
                        passed.push(step.becomes.clone());
                        continue;
                    }
                    self.second_half(step, &new, &old, true)?;
                }
                Stands::New if step.folder || hands::is_it(&new, step.size, step.modified) => {
                    if step.folder {
                        // The folders that were made in it: under its old name nobody would find them again.
                        remove_made();
                    }
                    if let Some(folder) = old.parent().filter(|folder| !folder.is_dir()) {
                        hands::make_folder(folder, new.parent().unwrap_or(&new))?;
                    }
                    let renamed = {
                        let _names = self.services.lifecycle.hold_names();
                        let renamed = !step.copies && hands::rename(&new, &old)?;
                        if renamed {
                            self.at(Point::Renamed)?;
                            self.write_path(step, true)?;
                        }
                        renamed
                    };
                    if renamed {
                        self.at(Point::Written)?;
                    } else if step.folder {
                        return Err(Halt::Why(format!("The folder {} is on another disk now.", step.becomes)));
                    } else {
                        self.over(step, &new, &old, true)?;
                    }
                }
                // This step was never done, or is taken back already.
                _ if matches!(step.state.as_str(), "open" | "undone") => {}
                Stands::New | Stands::Both | Stands::Nowhere => passed.push(step.becomes.clone()),
            }
        }
        self.at(Point::AllSteps)?;
        remove_made();
        self.tidy(roots, &steps, true);
        Ok(passed)
    }

    /// Something went wrong in a title: it is as before, and held back.
    fn back(&self, title: &Title) -> Result<(), Halt> {
        let why: Option<String> =
            self.db().read()?.query_row("SELECT why FROM takeover_go_title WHERE id = ?1", [title.id], |r| r.get(0))?;
        let mut why = why.unwrap_or_else(|| "Something went wrong.".into());
        if let Ok(roots) = self.roots(title)? {
            self.reachable(title, &roots, &self.steps(title.id)?)?;
            let passed = self.backwards(title, &roots)?;
            if let Some(path) = passed.first() {
                why = format!("{why} {path} could not get its old name back.");
            }
        }
        self.set(title, "held", Some(&why))?;
        Ok(())
    }

    /// As before the Go: the names, the rules, and nothing touches it.
    fn undo(&self, title: &Title) -> Result<(), Halt> {
        let mut title = title.clone();
        let Some(mut before) = title.before.clone() else { return Err(Halt::Why("Nobody knows how it was.".into())) };
        let there: bool = self.db().read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM title WHERE id = ?1)",
            [title.title_id],
            |r| r.get(0),
        )?;
        if !there {
            return Err(Halt::Why("The title is not in AlphaReign any more.".into()));
        }
        // The library of the old folder went when it was empty. Another title may have brought it back just now.
        (title.library_id, title.into) = self.libraries_of(title.id)?;
        if let Some(gone) = title.library_id.filter(|library| *library < 0) {
            title.library_id = Some(self.bring_back(-gone)?);
        }
        let steps = self.steps(title.id)?;
        let place = self.roots(&title)?;
        // Without the library they went into, nobody can say where they are.
        if let (Err(why), true) = (&place, title.into.is_some() && !steps.is_empty()) {
            return Err(Halt::Why(why.clone()));
        }
        if !before.undone {
            self.nobody_watches(title.title_id)?;
            if let Ok(roots) = &place {
                self.reachable(&title, roots, &steps)?;
                for step in &steps {
                    let stands = hands::stands(&step.old_path(roots), &step.new_path(roots));
                    if stands == Stands::Both && step.state == "done" {
                        return Err(Halt::Why(format!("The name {} is taken now.", step.path)));
                    }
                }
            }
            before.undone = true;
            self.db().write_through(|tx| {
                if let Some(at) = before.whole {
                    tx.execute(
                        "INSERT OR IGNORE INTO hands_off_title (title_id, at) VALUES (?1, ?2)",
                        [title.title_id, at],
                    )?;
                }
                for (item, at) in &before.items {
                    tx.execute(
                        "INSERT OR IGNORE INTO hands_off_item (item_id, at) SELECT id, ?2 FROM item WHERE id = ?1",
                        [item, at],
                    )?;
                }
                tx.execute(
                    "UPDATE takeover_go_title SET before = ?2 WHERE id = ?1",
                    params![title.id, serde_json::to_string(&before).unwrap_or_default()],
                )
            })?;
            title.before = Some(before.clone());
            self.at(Point::HandsOffAgain)?;
        }
        // What the Go asked for, nobody asks for any more.
        let request: Option<(i64, i64)> = self
            .db()
            .read()?
            .query_row(
                "SELECT r.id, r.user_id FROM request r JOIN takeover_go_title t ON t.request_id = r.id
                  WHERE t.id = ?1 AND r.state IN ('active', 'pending')",
                [title.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((request, user)) = request {
            self.services.lifecycle.cancel_request(user, true, request)?;
        }
        let mut passed = Vec::new();
        if let Ok(roots) = &place {
            self.reachable(&title, roots, &steps)?;
            passed = self.backwards(&title, roots)?;
        }
        self.at(Point::AllBack)?;
        let profile = before.profile.filter(|id| self.services.catalog.quality_profile(*id).is_ok());
        self.db().write_through(|tx| {
            if let (Some(from), Some(into)) = (title.library_id, title.into) {
                change_library(tx, title.title_id, into, from)?;
            }
            tx.execute(
                "UPDATE title SET quality_profile_id = ?2, retention = ?3 WHERE id = ?1",
                params![title.title_id, profile, before.retention],
            )
        })?;
        let why = (!passed.is_empty()).then(|| {
            let more = if passed.len() > 1 { format!(", and {} more", passed.len() - 1) } else { String::new() };
            format!("Passed over, as it was replaced, renamed or deleted since: {}{more}.", passed[0])
        });
        self.set(&title, "undone", why.as_deref())?;
        Ok(())
    }

    // ----- what the apps waited for -----------------------------------------------------------

    fn ask(&self, title: &Title, made: &Made) -> Result<(), Halt> {
        let before = title.before.clone().unwrap_or_default();
        let user = self.user_of(title.go_id)?;
        let asked = || -> TakeoverResult<Option<i64>> {
            Ok(self
                .db()
                .read()?
                .query_row(
                    "SELECT min(id) FROM request WHERE title_id = ?1 AND user_id = ?2 AND id > ?3",
                    [title.title_id, user, before.last_request],
                    |r| r.get(0),
                )
                .optional()?
                .flatten())
        };
        if before.whole.is_some() && asked()?.is_none() {
            let scope =
                Scope { titles: HashSet::from([title.title_id]), only: Some(title.title_id), ..Default::default() };
            take_over(&self.services, &scope, &made.apps_for(title.title_id), &made.choices, user, Stage::Asks)?;
        } else {
            self.services.lifecycle.settle_watched(Some(title.title_id))?;
            self.services.lifecycle.top_up_all(Some(title.title_id))?;
            // Killed after the request was written down and before what it asks for was. The look above passes over a
            // film that is there.
            if let Some(request) = asked()?.filter(|_| before.whole.is_some()) {
                self.services.lifecycle.top_up(request)?;
            }
        }
        self.at(Point::Asked)?;
        let request = asked()?.filter(|_| before.whole.is_some());
        self.db().write_through(|tx| {
            tx.execute(
                // Somebody may want it back in this very moment.
                "UPDATE takeover_go_title SET state = iif(state = 'free', 'done', state), why = NULL, request_id = ?2, changed_at = ?3
                  WHERE id = ?1",
                params![title.id, request, now()],
            )
        })?;
        Ok(())
    }
}

/// A title is one of another library from now on. Its live files are there already. Those that were deleted are its
/// history, and go along.
fn change_library(conn: &Connection, title: i64, from: i64, into: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE title SET library_id = ?3 WHERE id = ?1 AND library_id = ?2", [title, from, into])?;
    conn.execute(
        "UPDATE media_file SET library_id = ?3
          WHERE library_id = ?2 AND deleted_at IS NOT NULL AND kept_path IS NULL
            AND item_id IN (SELECT id FROM item WHERE title_id = ?1)",
        [title, from, into],
    )?;
    Ok(())
}

/// Work with files does not hold up the others.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> TakeoverResult<T> + Send + 'static) -> TakeoverResult<T> {
    tokio::task::spawn_blocking(work).await.map_err(|error| TakeoverError::Stopped(format!("It broke off: {error}")))?
}
