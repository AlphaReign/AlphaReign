//! Moving over, part 4: done (docs/takeover.md). Says whether the old apps are still needed, and what is left. It is
//! worked out from what is there, every time it is asked. Nothing here removes or switches off anything.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, now, thousands};
use ar_lifecycle::Lifecycle;
use ar_sources::{AppKind, AppTitle};
use serde::{Deserialize, Serialize};

use crate::go::{Only, ids_of, titles_for};
use crate::list::{Lists, Services};
use crate::{Choice, Data, TakeoverResult, UnseenData, apps, counted};

/// The event that notifications can be sent for, and the kind of the message in the app.
pub const DONE: &str = "takeover_done";

/// So many names are given as examples.
const SOME: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Nothing was imported.
    None,
    Almost,
    Done,
}

/// Something that is left, and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Left {
    /// `import`, `going`, `held`, `waits`, `unseen`, `files`, `people` or `apps`.
    pub kind: String,
    pub many: usize,
    pub what: String,
    pub todo: String,
    /// The first of them, with the reason where there is one.
    pub some: Vec<String>,
    /// Somebody can say that it may stay as it is.
    pub may_stay: bool,
}

/// Whether an old app is still needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAnswer {
    pub source_id: i64,
    pub name: String,
    pub kind: String,
    pub needed: bool,
    /// What only it still does, or what to know about it. Each a sentence.
    pub says: Vec<String>,
    /// How to switch it off so that it deletes nothing.
    pub off: Option<String>,
    /// It is not needed, and these stay where only it knows them, as somebody said: for the message.
    #[serde(skip)]
    pub stay: Option<String>,
}

/// Files that were chosen to go and are still there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GoesLater {
    pub files: usize,
    pub bytes: i64,
    /// Why, and when they go: sentences.
    pub says: String,
}

/// Plex or Jellyfin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Player {
    pub name: String,
    pub kind: String,
    pub says: String,
}

/// What was planned, and what of it is there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Beside {
    /// As in the list: `moved`, `renamed`, `converted`, `better`, `fetched`, `deleted` or `stays`.
    pub what: String,
    pub planned: i64,
    pub done: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// When the first and the last Go was pressed, and when the last was through.
    pub begun: i64,
    pub pressed: i64,
    pub finished: Option<i64>,
    pub titles: i64,
    /// By the state of the title: `done`, `held`, `undone` and the others of a Go.
    pub states: BTreeMap<String, i64>,
    pub files: Vec<Beside>,
}

/// A report as it was when it was said that the takeover is done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Told {
    pub id: i64,
    pub at: i64,
    pub report: Report,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: State,
    /// Since when it was said to be done.
    pub since: Option<i64>,
    pub left: Vec<Left>,
    /// Files that stay left alone as it was chosen: they would be deleted otherwise.
    pub stays: usize,
    /// What just-in-time still deletes of it, as it was chosen. It is done all the same: nobody has to do anything.
    pub goes_later: Option<GoesLater>,
    pub apps: Vec<AppAnswer>,
    pub players: Vec<Player>,
    /// As it is now. None before the first Go.
    pub report: Option<Report>,
    /// The reports of before, newest first.
    pub told: Vec<Told>,
}

/// Something the import did not bring in: its key, what is shown, and which kind of [`Left`] it is.
struct Out {
    key: String,
    shown: String,
    kind: &'static str,
    /// Each app it is from, with the files it has of it that are not in the media folder.
    of: Vec<(i64, usize)>,
    files: usize,
    /// Where an app keeps it: the app and the folder.
    root: Option<(i64, String)>,
}

struct Run {
    id: i64,
    sources: Choice,
    people: Option<Vec<(i64, i64)>>,
}

#[derive(Clone)]
pub struct Done {
    services: Services,
}

fn files(many: usize) -> String {
    counted(many, "file")
}

fn titles(many: usize) -> String {
    counted(many, "title")
}

impl Done {
    pub fn new(services: Services) -> Self {
        Self { services }
    }

    fn db(&self) -> &Db {
        &self.services.db
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.services.lifecycle
    }

    pub fn status(&self) -> TakeoverResult<Status> {
        let told = self.told()?;
        let mut left = Vec::new();
        let (begun, open): (bool, i64) = self.db().read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM takeover_run WHERE state IN ('importing', 'stopped', 'done'))
                 OR EXISTS (SELECT 1 FROM hands_off_library),
                    (SELECT count(*) FROM takeover_line l JOIN takeover_run r ON r.id = l.run_id
                      WHERE r.state IN ('importing', 'stopped') AND r.id = (SELECT max(id) FROM takeover_run)
                        AND l.plan = 'take' AND l.result IS NULL)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !begun {
            return Ok(Status {
                state: State::None,
                since: None,
                left,
                stays: 0,
                goes_later: None,
                apps: Vec::new(),
                players: Vec::new(),
                report: None,
                told,
            });
        }
        if open > 0 {
            left.push(Left {
                kind: "import".into(),
                many: open as usize,
                what: format!("The import is not finished: {open} lines of it are open."),
                todo: "Let it go on, or make a new preview.".into(),
                some: Vec::new(),
                may_stay: false,
            });
        }
        let (stays, alone) = self.left_alone(&mut left)?;
        self.not_come_in(&mut left)?;
        let state = if left.is_empty() { State::Done } else { State::Almost };
        Ok(Status {
            since: told.first().map(|told| told.at).filter(|_| state == State::Done),
            state,
            stays,
            goes_later: self.goes_later()?,
            apps: self.apps(&alone, &left)?,
            players: self.players()?,
            left,
            report: self.report()?,
            told,
        })
    }

    /// The files of titles that were taken over that a list said are deleted, and that still wait for it.
    fn goes_later(&self) -> TakeoverResult<Option<GoesLater>> {
        // Asked first, as it takes connections of its own.
        let waiting: HashSet<i64> = self.lifecycle().goes_when_watched()?.into_iter().map(|(item, _)| item).collect();
        if waiting.is_empty() {
            return Ok(None);
        }
        let conn = self.db().read()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT m.item_id, m.library_id, m.path, m.size_bytes, coalesce(l.by_season, 0)
               FROM takeover_go_title t JOIN takeover_go g ON g.id = t.go_id
               JOIN takeover_list_file f ON f.list_id = g.list_id AND f.title_id = t.title_id AND f.what = 'deleted'
               JOIN media_file m ON m.item_id = f.item_id AND m.deleted_at IS NULL
               LEFT JOIN library l ON l.id = m.library_id
              WHERE t.id = (SELECT max(id) FROM takeover_go_title n WHERE n.title_id = t.title_id)
                AND t.state IN ('free', 'done')",
        )?;
        let mut rows = stmt.query([])?;
        // A file with two episodes is one file.
        let (mut files, mut by_season) = (BTreeMap::new(), false);
        while let Some(r) = rows.next()? {
            if waiting.contains(&r.get(0)?) {
                files.insert((r.get::<_, i64>(1)?, r.get::<_, String>(2)?), r.get::<_, i64>(3)?);
                by_season |= r.get::<_, bool>(4)?;
            }
        }
        if files.is_empty() {
            return Ok(None);
        }
        let (many, one) = (files.len(), files.len() == 1);
        let says = format!(
            "{} of the takeover {} still there and {} deleted later, as just-in-time was chosen: {} when the delay after watching is over{}. Nobody has to do anything for that.",
            counted(many, "file"),
            if one { "is" } else { "are" },
            if one { "is" } else { "are" },
            if one { "it goes" } else { "each goes" },
            if by_season { ", or when its whole season was watched" } else { "" },
        );
        Ok(Some(GoesLater { files: many, bytes: files.values().sum(), says }))
    }

    /// What is still left alone, and a Go that is open. Returns how many files stay so as it was chosen, and the titles
    /// that wait.
    fn left_alone(&self, left: &mut Vec<Left>) -> TakeoverResult<(usize, HashSet<i64>)> {
        // Those the page offers the Go for, with the newest list. Asked first: each question holds a connection, and one
        // that waits for a second while it has the first can wait for ever.
        let list = Lists::new(self.db().clone()).all()?.into_iter().find(|list| list.state == "ready");
        let list = list.filter(|list| list.summary.as_ref().is_some_and(|summary| !summary.only_looking));
        let conn = self.db().read()?;
        let going: i64 = conn.query_row(
            "SELECT (SELECT count(*) FROM takeover_go WHERE state IN ('going', 'paused')) +
                    (SELECT count(DISTINCT t.go_id) FROM takeover_go_title t JOIN takeover_go g ON g.id = t.go_id
                      WHERE g.state NOT IN ('going', 'paused')
                        AND t.state IN ('moving', 'moved', 'free', 'backing', 'undoing'))",
            [],
            |r| r.get(0),
        )?;
        if going > 0 {
            left.push(Left {
                kind: "going".into(),
                many: going as usize,
                what: "The takeover is going on, or paused.".into(),
                todo: "Let it go on to its end, or stop it.".into(),
                some: Vec::new(),
                may_stay: false,
            });
        }
        let mut stmt = conn.prepare(
            "SELECT t.id, t.name, h.title_id IS NOT NULL, n.state, n.why,
                    (SELECT count(*) FROM hands_off_item o JOIN item i ON i.id = o.item_id
                      WHERE i.title_id = t.id AND o.at <= coalesce(n.changed_at, 0)),
                    (SELECT count(*) FROM hands_off_item o JOIN item i ON i.id = o.item_id
                      WHERE i.title_id = t.id AND o.at > coalesce(n.changed_at, 0))
               FROM title t LEFT JOIN hands_off_title h ON h.title_id = t.id
               LEFT JOIN takeover_go_title n
                 ON n.id = (SELECT max(id) FROM takeover_go_title WHERE title_id = t.id)
              WHERE h.title_id IS NOT NULL
                 OR t.id IN (SELECT i.title_id FROM hands_off_item o JOIN item i ON i.id = o.item_id)
              ORDER BY t.sort_name, t.id",
        )?;
        let mut rows = stmt.query([])?;
        let (mut stays, mut held, mut waits) = (0, Vec::new(), Vec::new());
        let can_go: HashSet<i64> = match &list {
            Some(list) => titles_for(&conn, list.id, Only::Everything)?.into_iter().map(|title| title.0).collect(),
            None => HashSet::new(),
        };
        let mut in_the_list = 0;
        let mut alone = HashSet::new();
        while let Some(r) = rows.next()? {
            let (id, name): (i64, String) = (r.get(0)?, r.get(1)?);
            let (whole, state, why): (bool, Option<String>, Option<String>) = (r.get(2)?, r.get(3)?, r.get(4)?);
            let (before, since): (i64, i64) = (r.get(5)?, r.get(6)?);
            match state.as_deref() {
                // It was taken over, and these files were left so on purpose.
                Some("done") if !whole && since == 0 => {
                    stays += before as usize;
                    continue;
                }
                Some("held") => held.push(match why {
                    Some(why) => format!("{name}: {why}"),
                    None => name,
                }),
                // The Go that is going on says it already.
                Some("waits" | "moving" | "moved" | "free" | "backing" | "undoing") => {}
                Some("undone") => {
                    in_the_list += usize::from(can_go.contains(&id));
                    waits.push(format!("{name}: it was undone"));
                }
                _ => {
                    in_the_list += usize::from(can_go.contains(&id));
                    waits.push(name);
                }
            }
            alone.insert(id);
        }
        if !held.is_empty() {
            left.push(Left {
                kind: "held".into(),
                many: held.len(),
                what: format!("{} {} held back.", titles(held.len()), if held.len() == 1 { "is" } else { "are" }),
                todo: "Make the list again. It shows them as they are now, and the next Go takes them.".into(),
                some: held.into_iter().take(SOME).collect(),
                may_stay: false,
            });
        }
        if !waits.is_empty() {
            left.push(Left {
                kind: "waits".into(),
                many: waits.len(),
                what: format!(
                    "{} {} for the takeover.",
                    titles(waits.len()),
                    if waits.len() == 1 { "waits" } else { "wait" }
                ),
                todo: match (list, in_the_list) {
                    (None, _) => "Make a list, look at it, and press Go.",
                    (_, 0) => "Make the list again, look at it, and press Go.",
                    (_, many) if many == waits.len() => "Look at the list, and press Go.",
                    _ => "Look at the list, and press Go for those that are in it. Then make it again for the others.",
                }
                .into(),
                some: waits.into_iter().take(SOME).collect(),
                may_stay: false,
            });
        }
        Ok((stays, alone))
    }

    /// The imports that count: the newest, and older ones for what no newer one read.
    fn runs(&self) -> TakeoverResult<Vec<Run>> {
        let conn = self.db().read()?;
        let mut stmt =
            conn.prepare("SELECT id, sources, people FROM takeover_run WHERE state = 'done' ORDER BY id DESC")?;
        let all = stmt.query_map([], |r| {
            Ok(Run {
                id: r.get(0)?,
                sources: serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default(),
                people: r.get::<_, Option<String>>(2)?.and_then(|people| serde_json::from_str(&people).ok()),
            })
        })?;
        Ok(all.collect::<rusqlite::Result<_>>()?)
    }

    /// What was written down for a line, or what its words say: an older AlphaReign wrote only these.
    fn unseen(part: &str, data: &str, why: &str, shown: &str, apps: &[(i64, &str)]) -> Option<(Vec<i64>, UnseenData)> {
        if let Ok(Data::Unseen(data)) = serde_json::from_str(data) {
            return Some((data.source.into_iter().collect(), data));
        }
        let (who, files) = match part {
            "title" => (shown, 0),
            _ if shown == crate::plan::NOT_ON_THE_DISK => {
                let (who, rest) = why.split_once(" has ")?;
                (who, rest.split(' ').next().and_then(|many| many.parse().ok()).unwrap_or(1))
            }
            _ => return None,
        };
        let of = apps.iter().filter(|(_, label)| *label == who).map(|(id, _)| *id).collect();
        Some((of, UnseenData { source: None, files, root: None }))
    }

    /// What somebody said may stay as it is.
    fn may(&self) -> TakeoverResult<HashSet<String>> {
        let conn = self.db().read()?;
        let mut stmt = conn.prepare("SELECT what FROM takeover_may_stay")?;
        Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Everything the import did not bring in, also what may stay so.
    fn out(&self) -> TakeoverResult<Vec<Out>> {
        let mut out: Vec<Out> = Vec::new();
        let runs = self.runs()?;
        let root = self.services.catalog.libraries_root();
        let conn = self.db().read()?;
        let known: HashSet<String> = conn
            .prepare(
                "SELECT DISTINCT l.folder || '/' || f.path FROM media_file f JOIN library l ON l.id = f.library_id
                  WHERE f.deleted_at IS NULL",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut read: HashSet<i64> = HashSet::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        let sources: Vec<(i64, String, AppKind)> = conn
            .prepare("SELECT id, name, kind FROM import_source ORDER BY name")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<Vec<(i64, String, String)>>>()?
            .into_iter()
            .filter_map(|(id, name, kind)| AppKind::parse(&kind).map(|kind| (id, name, kind)))
            .collect();
        for (at, run) in runs.iter().enumerate() {
            // An older one only says something about an app that no newer one read.
            if at > 0 && run.sources.apps.iter().all(|app| read.contains(app)) {
                continue;
            }
            let before = read.clone();
            read.extend(&run.sources.apps);
            let apps: Vec<(i64, &str)> = sources
                .iter()
                .filter(|(id, ..)| run.sources.apps.contains(id))
                .map(|(id, _, kind)| (*id, kind.label()))
                .collect();
            let mut stmt = conn.prepare(
                "SELECT part, label, coalesce(note, why), shown, data FROM takeover_line
                  WHERE run_id = ?1 AND part IN ('file', 'title') AND (plan = 'skip' OR result = 'skipped') ORDER BY id",
            )?;
            let mut rows = stmt.query([run.id])?;
            while let Some(r) = rows.next()? {
                let (part, label, why, shown): (String, String, Option<String>, String) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                let on_the_disk = part == "file" && shown != crate::plan::NOT_ON_THE_DISK;
                let (of, unseen) =
                    match Self::unseen(&part, &r.get::<_, String>(4)?, why.as_deref().unwrap_or(""), &shown, &apps) {
                        // A newer import has read this app again, and says it better.
                        Some((of, _)) if !of.is_empty() && of.iter().all(|app| before.contains(app)) => continue,
                        Some((of, unseen)) => (of, Some(unseen)),
                        None => (Vec::new(), None),
                    };
                // It is known by now, or it is not there any more.
                if on_the_disk && (known.contains(&label) || std::fs::symlink_metadata(root.join(&label)).is_err()) {
                    continue;
                }
                let key = format!("{part}:{label}");
                let files = unseen.as_ref().map_or(0, |unseen| unseen.files);
                let of = of.into_iter().map(|app| (app, files));
                if let Some(at) = seen.get(&key) {
                    // Two apps have the same title.
                    for (app, files) in of {
                        if !out[*at].of.iter().any(|(known, _)| *known == app) {
                            out[*at].of.push((app, files));
                            out[*at].files += files;
                        }
                    }
                    continue;
                }
                seen.insert(key.clone(), out.len());
                out.push(Out {
                    key,
                    shown: why.map_or_else(|| label.clone(), |why| format!("{label}: {why}")),
                    kind: if part == "file" && !on_the_disk { "unseen" } else { "files" },
                    of: of.collect(),
                    files,
                    root: unseen.and_then(|unseen| Some((unseen.source?, unseen.root?))),
                });
            }
        }
        let other = |key: String, shown: String, kind| Out { key, shown, kind, of: Vec::new(), files: 0, root: None };
        for (id, name, kind) in &sources {
            if matches!(kind, AppKind::Sonarr | AppKind::Radarr) && !read.contains(id) {
                out.push(other(format!("app:{id}"), name.clone(), "apps"));
            }
        }
        let mut stmt = conn.prepare(
            "SELECT DISTINCT a.media_server_id, a.user_id, s.name, u.username FROM linked_account a
               JOIN media_server s ON s.id = a.media_server_id JOIN user u ON u.id = a.user_id ORDER BY u.username, s.name",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (server, user): (i64, i64) = (r.get(0)?, r.get(1)?);
            let came = runs.iter().any(|run| match &run.people {
                Some(people) => people.contains(&(server, user)),
                None => run.sources.servers.contains(&server),
            });
            if !came {
                let shown = format!("{} from {}", r.get::<_, String>(3)?, r.get::<_, String>(2)?);
                out.push(other(format!("person:{server}:{user}"), shown, "people"));
            }
        }
        Ok(out)
    }

    fn not_come_in(&self, left: &mut Vec<Left>) -> TakeoverResult<()> {
        let may = self.may()?;
        let out: Vec<Out> = self.out()?.into_iter().filter(|out| !may.contains(&out.key)).collect();
        let not_seen: Vec<&Out> = out.iter().filter(|out| out.kind == "unseen").collect();
        if !not_seen.is_empty() {
            let has: usize = not_seen.iter().map(|out| out.files).sum();
            left.push(Left {
                kind: "unseen".into(),
                many: not_seen.len(),
                what: format!(
                    "{} of {} {} not in the media folder.",
                    files(has),
                    titles(not_seen.len()),
                    if has == 1 { "is" } else { "are" }
                ),
                todo: format!(
                    "Most likely the folder they are in is not in the media folder yet.{} Put it there, or choose the folder above both as the media folder, and import again. Only if they are to stay outside, or are gone from the disk, say that they may stay as they are: then nobody looks after them when the old app is off.",
                    self.where_they_are(&not_seen)?
                ),
                some: not_seen.iter().take(SOME).map(|out| out.shown.clone()).collect(),
                may_stay: true,
            });
        }
        for kind in ["files", "people", "apps"] {
            let of: Vec<String> = out.iter().filter(|out| out.kind == kind).map(|out| out.shown.clone()).collect();
            if of.is_empty() {
                continue;
            }
            let many = of.len();
            let (what, todo) = match kind {
                "files" => (
                    format!(
                        "{} {} could not come in with the import.",
                        thousands(many as i64),
                        if many == 1 { "file or title" } else { "files or titles" }
                    ),
                    "Put them right and import again, or say that they may stay as they are. AlphaReign never touches them.",
                ),
                "people" => (
                    "Watch marks were not imported yet.".to_string(),
                    "Import again with this media server, or say that it may stay so.",
                ),
                _ => (
                    format!("{} was never imported from.", of.join(" and ")),
                    "Import from it, or say that it may stay so.",
                ),
            };
            left.push(Left {
                kind: kind.into(),
                many,
                what,
                todo: todo.into(),
                some: of.into_iter().take(SOME).collect(),
                may_stay: true,
            });
        }
        Ok(())
    }

    /// Where the apps keep what is not in the media folder, as a sentence. Empty when it was not written down.
    fn where_they_are(&self, out: &[&Out]) -> TakeoverResult<String> {
        let mut roots: BTreeMap<i64, BTreeMap<&str, usize>> = BTreeMap::new();
        for (app, root) in out.iter().filter_map(|out| out.root.as_ref()) {
            *roots.entry(*app).or_default().entry(root.as_str()).or_default() += 1;
        }
        let conn = self.db().read()?;
        let mut says = String::new();
        for (app, roots) in roots {
            let name: Option<String> =
                conn.query_row("SELECT name FROM import_source WHERE id = ?1", [app], |r| r.get(0)).optional()?;
            let Some(name) = name else { continue };
            // Those with the most first.
            let mut roots: Vec<(&str, usize)> = roots.into_iter().collect();
            roots.sort_by_key(|(_, many)| std::cmp::Reverse(*many));
            let roots: Vec<&str> = roots.into_iter().take(SOME).map(|(root, _)| root).collect();
            says.push_str(&format!(" {name} keeps them in {}.", roots.join(" and ")));
        }
        Ok(says)
    }

    /// Somebody has seen what did not come in, and it may stay as it is: all of it, or these kinds of [`Left`]. What
    /// does not come in later is named again.
    pub fn may_stay(&self, kinds: Option<&[String]>) -> TakeoverResult<()> {
        let mut out = self.out()?;
        out.retain(|out| kinds.is_none_or(|kinds| kinds.iter().any(|kind| kind == out.kind)));
        let mut conn = self.db().write();
        let tx = conn.transaction()?;
        for out in out {
            tx.execute("INSERT OR IGNORE INTO takeover_may_stay (what, at) VALUES (?1, ?2)", params![out.key, now()])?;
        }
        tx.commit()?;
        Ok(())
    }

    // ----- the old apps -----------------------------------------------------------------------

    fn apps(&self, alone: &HashSet<i64>, left: &[Left]) -> TakeoverResult<Vec<AppAnswer>> {
        let sources: Vec<(i64, String, String)> = {
            let conn = self.db().read()?;
            let mut stmt = conn.prepare("SELECT id, name, kind FROM import_source ORDER BY name")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        // The ids of what is left alone, to find it in the apps.
        let ids: HashSet<(String, String)> = {
            let conn = self.db().read()?;
            let mut stmt = conn.prepare("SELECT title_id, source, value FROM external_id")?;
            let mut rows = stmt.query([])?;
            let mut ids = HashSet::new();
            while let Some(r) = rows.next()? {
                if alone.contains(&r.get(0)?) {
                    ids.insert((r.get(1)?, r.get(2)?));
                }
            }
            ids
        };
        let waits = |title: &AppTitle| {
            ids_of(title).known().into_iter().any(|(source, value)| ids.contains(&(source.to_string(), value)))
        };
        let (out, may) = (self.out()?, self.may()?);
        let mut answers = Vec::new();
        for (source_id, name, kind) in sources {
            let Some(app) = AppKind::parse(&kind) else { continue };
            let mut says = Vec::new();
            let (mut needed, mut stay) = (false, None);
            if app == AppKind::Shoko {
                if self.services.settings.get_bool("anidb.enabled") {
                    says.push("AlphaReign knows your anime files by AniDB itself.".to_string());
                    if !self.services.settings.get_bool("anidb.mylist") {
                        says.push(
                            "Only Shoko puts your files in your AniDB MyList now. AlphaReign does it when you switch that on in the settings, under AniDB."
                                .to_string(),
                        );
                    }
                } else {
                    says.push(
                        "Only Shoko asks AniDB about your files now. AlphaReign does it when you enter your AniDB account in the settings."
                            .to_string(),
                    );
                }
                says.push("Nothing of Shoko was imported but its titles. If it renames or moves files, switch that off in it: two apps would change the same files.".to_string());
                answers.push(AppAnswer {
                    source_id,
                    name,
                    kind,
                    needed,
                    says,
                    stay: None,
                    off: Some(
                        "Switch the program off. Do not let it delete files when you remove a folder from it.".into(),
                    ),
                });
                continue;
            }
            if out.iter().any(|out| out.key == format!("app:{source_id}")) {
                needed = true;
                says.push("AlphaReign never imported from it, so it does not know what is in it.".into());
            }
            // What it has and AlphaReign does not: nobody else looks after that, unless somebody said that it may stay so.
            let has = |stays: bool| {
                let of = out.iter().filter(|out| may.contains(&out.key) == stays);
                let of: Vec<(bool, usize)> = of
                    .flat_map(|out| {
                        out.of.iter().filter(|(app, _)| *app == source_id).map(|(_, n)| (out.kind == "unseen", *n))
                    })
                    .collect();
                let many: usize = of.iter().filter(|(unseen, _)| *unseen).map(|(_, files)| files).sum();
                (many, of.iter().filter(|(unseen, _)| !unseen).count())
            };
            let (unseen, unknown) = has(false);
            if unseen > 0 {
                needed = true;
                let them = if unseen == 1 { "it" } else { "them" };
                says.push(format!(
                    "It has {} that AlphaReign does not find in the media folder, so only {name} looks after {them}.",
                    files(unseen)
                ));
            }
            if unknown > 0 {
                needed = true;
                says.push(format!("{} of it could not come in. Only {name} knows more about that.", titles(unknown)));
            }
            if let Some((_, read)) = apps::remembered(self.db(), source_id)? {
                let many = read.titles.iter().filter(|title| waits(title)).count();
                if many > 0 {
                    needed = true;
                    let wait = if many == 1 { "waits" } else { "wait" };
                    says.push(format!("{} that came from it still {wait} for the takeover.", titles(many)));
                }
            } else if !alone.is_empty() && !needed {
                needed = true;
                says.push("What it looks after waits for the takeover.".into());
            }
            if !needed {
                let (unseen, unknown) = has(true);
                stay = match (unseen, unknown) {
                    (0, 0) => None,
                    (many, 0) => Some(files(many)),
                    (0, many) => Some(titles(many)),
                    (some, others) => Some(format!("{} and {}", files(some), titles(others))),
                };
                let of_all = left.iter().any(|left| left.kind == "files");
                says.push(match &stay {
                    Some(many) => format!(
                        "AlphaReign looks after every title it brought in from here. {many} of {name} may stay where they are, as you said: nobody looks after them when it is off."
                    ),
                    None if of_all => "AlphaReign looks after every title it brought in from here. What could not come in is named above.".into(),
                    None => "AlphaReign looks after everything that came from it.".to_string(),
                });
                says.push(
                    "AlphaReign did not look at what else you set up in it, such as its own import lists and messages."
                        .into(),
                );
            }
            let off = (!needed).then(|| {
                format!("Switch the program off. That is enough, and it deletes nothing. Do not delete titles in {name}: it offers to delete their files too.")
            });
            answers.push(AppAnswer { source_id, name, kind, needed, says, off, stay });
        }
        Ok(answers)
    }

    /// Plex and Jellyfin. They may stay for good, and nobody is told to remove them.
    fn players(&self) -> TakeoverResult<Vec<Player>> {
        let conn = self.db().read()?;
        let mut stmt = conn.prepare("SELECT name, kind FROM media_server WHERE enabled = 1 ORDER BY name")?;
        let players = stmt
            .query_map([], |r| {
                let name: String = r.get(0)?;
                Ok(Player {
                    says: format!(
                        "{name} can stay for as long as you like. It plays the same files, and what is watched there is marked here too."
                    ),
                    name,
                    kind: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(players)
    }

    // ----- the report -------------------------------------------------------------------------

    /// What was planned for the titles of every Go, beside what is there now.
    fn report(&self) -> TakeoverResult<Option<Report>> {
        /// The newest Go of each title, with its list.
        const MINE: &str = "WITH mine AS (
                SELECT t.title_id, t.state, t.changed_at, g.list_id FROM takeover_go_title t JOIN takeover_go g ON g.id = t.go_id
                 WHERE t.id = (SELECT max(id) FROM takeover_go_title n WHERE n.title_id = t.title_id))";
        let conn = self.db().read()?;
        let gos: Option<(i64, i64, Option<i64>)> = conn
            .query_row(
                "SELECT min(created_at), max(created_at), max(finished_at) FROM takeover_go HAVING count(*) > 0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((begun, pressed, finished)) = gos else { return Ok(None) };
        let states: BTreeMap<String, i64> = conn
            .prepare(&format!("{MINE} SELECT state, count(*) FROM mine GROUP BY state"))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut files: Vec<Beside> = conn
            .prepare(&format!(
                "{MINE}, planned AS (
                    SELECT f.what, f.bytes, f.item_id, mine.state IN ('free', 'done') AS over, mine.changed_at,
                           (SELECT max(m.added_at) FROM media_file m WHERE m.item_id = f.item_id AND m.deleted_at IS NULL) AS newest
                      FROM mine JOIN takeover_list_file f ON f.list_id = mine.list_id AND f.title_id = mine.title_id)
                 SELECT what, count(*), sum(bytes), sum(CASE what
                            WHEN 'fetched' THEN over AND newest IS NOT NULL
                            WHEN 'better' THEN over AND coalesce(newest, 0) > changed_at
                            WHEN 'deleted' THEN over AND newest IS NULL
                            ELSE over END)
                   FROM planned GROUP BY what"
            ))?
            .query_map([], |r| {
                Ok(Beside { what: r.get(0)?, planned: r.get(1)?, bytes: r.get(2)?, done: r.get(3)? })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(converted) = files.iter_mut().find(|beside| beside.what == "converted") {
            // Those that the converter would still take are not done.
            let open: HashSet<i64> =
                self.services.importer.would_convert()?.into_iter().map(|(item, _)| item).collect();
            let of: BTreeSet<i64> = conn
                .prepare(&format!(
                    "{MINE} SELECT DISTINCT f.item_id FROM mine
                       JOIN takeover_list_file f ON f.list_id = mine.list_id AND f.title_id = mine.title_id
                      WHERE f.what = 'converted' AND f.item_id IS NOT NULL AND mine.state IN ('free', 'done')"
                ))?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            converted.done = of.iter().filter(|item| !open.contains(item)).count() as i64;
        }
        let order = ["moved", "renamed", "deleted", "converted", "better", "fetched", "stays"];
        files.sort_by_key(|beside| order.iter().position(|what| *what == beside.what));
        Ok(Some(Report { begun, pressed, finished, titles: states.values().sum(), states, files }))
    }

    /// The reports that were kept, newest first.
    fn told(&self) -> TakeoverResult<Vec<Told>> {
        let conn = self.db().read()?;
        let mut stmt = conn.prepare("SELECT id, at, report FROM takeover_done ORDER BY id DESC LIMIT 20")?;
        let told = stmt
            .query_map([], |r| {
                let report: String = r.get(2)?;
                Ok(Told { id: r.get(0)?, at: r.get(1)?, report: serde_json::from_str(&report).unwrap_or_default() })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(told)
    }

    /// Say it when it is true: once for each takeover. Called when something that was left may be over. Returns whether
    /// it was said now.
    pub fn say(&self) -> TakeoverResult<bool> {
        let pressed: Option<i64> = self.db().read()?.query_row(
            "SELECT max(g.created_at) FROM takeover_go g
              WHERE EXISTS (SELECT 1 FROM takeover_go_title t WHERE t.go_id = g.id AND t.state = 'done')",
            [],
            |r| r.get(0),
        )?;
        let Some(pressed) = pressed else { return Ok(false) };
        let newest: Option<(i64, i64, bool)> = self
            .db()
            .read()?
            .query_row("SELECT id, at, told FROM takeover_done ORDER BY id DESC LIMIT 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let id = match newest {
            // The server stopped between writing it down and saying it.
            Some((id, _, false)) => id,
            Some((_, at, true)) if at >= pressed => return Ok(false),
            _ => {
                let status = self.status()?;
                let (State::Done, Some(report)) = (status.state, status.report) else { return Ok(false) };
                let conn = self.db().write();
                conn.execute(
                    "INSERT INTO takeover_done (at, report) VALUES (max(?1, ?2), ?3)",
                    params![now(), pressed, serde_json::to_string(&report).unwrap_or_default()],
                )?;
                conn.last_insert_rowid()
            }
        };
        let status = self.status()?;
        let over: Vec<String> = status.apps.iter().filter(|app| !app.needed).map(|app| app.name.clone()).collect();
        let report = status.report.unwrap_or_default();
        let renamed: i64 =
            report.files.iter().filter(|f| matches!(f.what.as_str(), "renamed" | "moved")).map(|f| f.done).sum();
        let many = report.states.get("done").copied().unwrap_or(0) as usize;
        let mut message = format!(
            "The takeover is done. AlphaReign looks after {}, and {} got another name.",
            titles(many),
            files(renamed as usize)
        );
        if !over.is_empty() {
            let verb = if over.len() == 1 { "is" } else { "are" };
            message.push_str(&format!(" {} {verb} not needed any more.", over.join(" and ")));
        }
        for (name, many) in status.apps.iter().filter_map(|app| Some((&app.name, app.stay.as_ref()?))) {
            message.push_str(&format!(" {many} of {name} stay where they are, as you said."));
        }
        if let Some(later) = &status.goes_later {
            message.push_str(&format!(" {}", later.says));
        }
        message.push_str(" The report is in the settings, under Import.");
        let user: Option<i64> = self.db().read()?.query_row(
            "SELECT (SELECT g.user_id FROM takeover_go g ORDER BY g.id DESC LIMIT 1)",
            [],
            |r| r.get(0),
        )?;
        if let Some(user) = user {
            self.lifecycle().tell(user, DONE, None, &message)?;
        }
        self.lifecycle().record(DONE, None, None, None, &message)?;
        self.db().write().execute("UPDATE takeover_done SET told = 1 WHERE id = ?1", [id])?;
        Ok(true)
    }
}
