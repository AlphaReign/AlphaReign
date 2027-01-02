//! Moving over, part 2: the list of what AlphaReign will do with the files (docs/takeover.md).
//!
//! It is made on a copy of the database in which the takeover has already happened. There the functions of the real
//! run are asked what they would do. Nothing they write reaches the real database, and no job they ask for runs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ar_catalog::{Catalog, Library, QualityProfile, QualityProfileInput};
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, Settings, now, thousands};
use ar_import::Importer;
use ar_import::convert::Needed;
use ar_import::rename::{RenamePlan, RenameStep};
use ar_indexers::night::Wish;
use ar_indexers::{CustomFormat, Indexers};
use ar_jobs::Jobs;
use ar_lifecycle::Lifecycle;
use ar_rules::FileRules;
use ar_sources::{AppKind, AppProfile, AppRules, AppTitle, Connections, Ids};
use ar_stream::Streaming;
use serde::{Deserialize, Serialize};

use crate::into::{self, Copies, Crossings, Into, OldFolder};
use crate::moves::{self, Moves, Whose};
use crate::rules::{self, Taken};
use crate::titles::{code, label};
use crate::{TakeoverError, TakeoverResult, counted};

/// Job that makes a list. Payload: `listId`.
pub const JOB_LIST: &str = "takeover_list";

/// The copy of the database, while a list is made.
const COPY: &str = "takeover-list.db";
/// Another one, for what would be deleted if it was chosen.
const SECOND_COPY: &str = "takeover-list-2.db";
/// So many lists are kept: the one that is shown, and the one that is being made.
const KEEP_LISTS: i64 = 2;

/// Whose rule holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Theirs,
    Ours,
}

/// What was chosen, by the key of the rule. A rule that is not in it is as it is beforehand.
pub type Choices = BTreeMap<String, Side>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Deleted,
    Moved,
    Renamed,
    Converted,
    Better,
    Fetched,
    Stays,
}

impl What {
    const ALL: [Self; 7] =
        [Self::Deleted, Self::Moved, Self::Renamed, Self::Converted, Self::Better, Self::Fetched, Self::Stays];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deleted => "deleted",
            Self::Moved => "moved",
            Self::Renamed => "renamed",
            Self::Converted => "converted",
            Self::Better => "better",
            Self::Fetched => "fetched",
            Self::Stays => "stays",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|what| what.as_str() == s)
    }
}

/// A rule of theirs beside ours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub key: String,
    /// What it is about, such as "Quality profile".
    pub about: String,
    /// Which one: the profile of an app, or a library.
    pub name: String,
    pub theirs: Option<String>,
    pub ours: Option<String>,
    /// `same`, `differs`, or `absent` when only one side has it.
    pub verdict: String,
    /// What to know before choosing, each a sentence.
    pub notes: Vec<String>,
    /// Whose rule holds in this list. None when there is nothing to choose.
    pub chosen: Option<Side>,
    /// How many titles it is for.
    pub titles: usize,
    /// For a just-in-time library: how many files go when ours holds, and their size.
    pub deletes: Option<(usize, i64)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sum {
    pub files: usize,
    pub bytes: i64,
}

/// How long the search for better files takes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Search {
    /// Files to look for.
    pub files: usize,
    /// True: at night. False: a few at a time by day, as the search at night is off.
    pub at_night: bool,
    /// Better files a night brings at most, and questions it may send to one indexer.
    pub most_files: i64,
    pub most_calls: i64,
    /// About so many nights, or days, when something better is found for each. None when nobody can be asked.
    pub nights: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// True when nothing waits for its takeover any more: the list shows every title, with the rules of today.
    pub only_looking: bool,
    pub titles: usize,
    /// Files the list is about.
    pub files: Sum,
    /// By what becomes of them. A file can be in more than one.
    pub counts: BTreeMap<String, Sum>,
    /// About how much room the fetched files take, and how much more the better ones, when they are as large as what
    /// is there of their kind. None when there is nothing to go by.
    pub fetched_bytes: Option<i64>,
    pub better_bytes: Option<i64>,
    pub search: Search,
    pub warnings: Vec<String>,
    pub rules: Vec<Rule>,
    /// The old folders that the import made libraries for, and where their files go.
    #[serde(default)]
    pub folders: Vec<OldFolder>,
    /// Files that are written once more because they go to another disk, for each disk. Empty: none is.
    #[serde(default)]
    pub copies: Vec<Copies>,
}

/// One thing that becomes of one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListFile {
    pub id: i64,
    pub media_file_id: Option<i64>,
    pub label: String,
    pub what: String,
    /// The key of the rule that causes it.
    pub rule: String,
    pub why: String,
    pub path: Option<String>,
    pub becomes: Option<String>,
    pub bytes: i64,
}

/// Something that lies beside the files of a title, and where it is after the Go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Beside {
    pub path: String,
    /// None: it stays where it is.
    pub becomes: Option<String>,
    pub bytes: i64,
}

/// A title of the list, with how many of its files become what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListTitle {
    pub title_id: i64,
    pub title: String,
    pub library: String,
    /// The library its files go into, when that is another one. `becomes` of them is inside that one.
    pub into: Option<String>,
    pub counts: BTreeMap<String, Sum>,
    /// The place of the title in the list, to ask for the ones after it.
    pub place: i64,
    /// `waits`: it can be taken over with this list. `undone`: it was, and was undone; that needs a new list. `over`:
    /// AlphaReign looks after it.
    pub now: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    pub id: i64,
    /// `making`, `ready` or `failed`.
    pub state: String,
    pub choices: Choices,
    /// What was chosen for the old folders.
    pub into: Into,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    pub step: Option<String>,
    pub error: Option<String>,
    pub summary: Option<Summary>,
}

/// What the web asks of a list: needs only the database.
#[derive(Clone)]
pub struct Lists {
    db: Db,
}

impl Lists {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    /// The lists that are kept, newest first.
    pub fn all(&self) -> TakeoverResult<Vec<List>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, state, choices, created_at, finished_at, step, error, summary, into_libraries
               FROM takeover_list ORDER BY id DESC",
        )?;
        let lists = stmt
            .query_map([], |r| {
                Ok(List {
                    id: r.get(0)?,
                    state: r.get(1)?,
                    choices: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                    into: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
                    created_at: r.get(3)?,
                    finished_at: r.get(4)?,
                    step: r.get(5)?,
                    error: r.get(6)?,
                    summary: r.get::<_, Option<String>>(7)?.and_then(|s| serde_json::from_str(&s).ok()),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(lists)
    }

    pub fn get(&self, id: i64) -> TakeoverResult<List> {
        self.all()?.into_iter().find(|list| list.id == id).ok_or(TakeoverError::NotFound("The list"))
    }

    /// Begin a new list. The one before stays until this one is ready.
    pub fn begin(&self, user_id: i64, choices: &Choices) -> TakeoverResult<List> {
        self.begin_into(user_id, choices, &Into::new())
    }

    /// The same, with what was chosen for the old folders.
    pub fn begin_into(&self, user_id: i64, choices: &Choices, into: &Into) -> TakeoverResult<List> {
        let id = {
            let conn = self.db.write();
            let made = conn.execute(
                "INSERT INTO takeover_list (user_id, state, choices, created_at, into_libraries)
                 SELECT ?1, 'making', ?2, ?3, ?4
                  WHERE NOT EXISTS (SELECT 1 FROM takeover_list WHERE state = 'making')
                    AND NOT EXISTS (SELECT 1 FROM takeover_run WHERE state = 'importing')
                    AND NOT EXISTS (SELECT 1 FROM takeover_go WHERE state IN ('going', 'paused'))
                    AND NOT EXISTS (SELECT 1 FROM takeover_go_title WHERE state IN ('backing', 'undoing'))",
                params![
                    user_id,
                    serde_json::to_string(choices).unwrap_or_default(),
                    now(),
                    serde_json::to_string(into).unwrap_or_default()
                ],
            )?;
            if made == 0 {
                return Err(TakeoverError::Invalid(
                    "A list is being made already, or an import or the takeover itself is going on. Wait until it is over.".into(),
                ));
            }
            let id = conn.last_insert_rowid();
            conn.execute(
                // One that was carried out stays: it says what was planned.
                "DELETE FROM takeover_list WHERE id != ?1 AND id NOT IN (SELECT list_id FROM takeover_go) AND id NOT IN
                    (SELECT id FROM takeover_list WHERE state = 'ready' ORDER BY id DESC LIMIT ?2)",
                [id, KEEP_LISTS - 1],
            )?;
            id
        };
        self.get(id)
    }

    /// Stop making a list.
    pub fn stop(&self, id: i64) -> TakeoverResult<List> {
        self.db.write().execute(
            "UPDATE takeover_list SET state = 'failed', step = NULL, error = 'It was stopped.', finished_at = ?2
              WHERE id = ?1 AND state = 'making'",
            params![id, now()],
        )?;
        self.get(id)
    }

    /// The titles of a list, by library and name; `what`: only those with a file that becomes that. `after`: the place
    /// of the last one that was shown.
    pub fn titles(&self, id: i64, what: Option<What>, after: i64, limit: i64) -> TakeoverResult<Vec<ListTitle>> {
        let conn = self.db.read()?;
        let now = crate::go::now_of_title("f.title_id", "?1");
        let mut stmt = conn.prepare(&format!(
            "WITH page AS (
                SELECT title_id, min(id) AS place FROM takeover_list_file WHERE list_id = ?1 GROUP BY title_id
                HAVING place > ?3 AND (?2 IS NULL OR sum(what = ?2) > 0) ORDER BY place LIMIT ?4)
             SELECT f.title_id, f.title, f.library, p.place, f.what, count(*), sum(f.bytes), {now},
                    (SELECT l.name FROM takeover_list_title n JOIN library l ON l.id = n.into_library
                      WHERE n.list_id = ?1 AND n.title_id = f.title_id)
               FROM page p JOIN takeover_list_file f ON f.list_id = ?1 AND f.title_id = p.title_id
              GROUP BY p.place, f.what ORDER BY p.place",
        ))?;
        let mut rows = stmt.query(params![id, what.map(What::as_str), after, limit.clamp(1, 500)])?;
        let mut titles: Vec<ListTitle> = Vec::new();
        while let Some(r) = rows.next()? {
            let title_id: i64 = r.get(0)?;
            if titles.last().is_none_or(|last| last.title_id != title_id) {
                titles.push(ListTitle {
                    title_id,
                    title: r.get(1)?,
                    library: r.get(2)?,
                    into: r.get(8)?,
                    place: r.get(3)?,
                    now: r.get(7)?,
                    counts: BTreeMap::new(),
                });
            }
            let sum = Sum { files: r.get::<_, i64>(5)? as usize, bytes: r.get(6)? };
            if let Some(title) = titles.last_mut() {
                title.counts.insert(r.get(4)?, sum);
            }
        }
        Ok(titles)
    }

    /// The files of a title of a list; `what`: only those that become that.
    pub fn files(&self, id: i64, title_id: i64, what: Option<What>) -> TakeoverResult<Vec<ListFile>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, media_file_id, label, what, rule, why, path, becomes, bytes FROM takeover_list_file
              WHERE list_id = ?1 AND title_id = ?2 AND (?3 IS NULL OR what = ?3) ORDER BY id",
        )?;
        let files = stmt
            .query_map(params![id, title_id, what.map(What::as_str)], |r| {
                Ok(ListFile {
                    id: r.get(0)?,
                    media_file_id: r.get(1)?,
                    label: r.get(2)?,
                    what: r.get(3)?,
                    rule: r.get(4)?,
                    why: r.get(5)?,
                    path: r.get(6)?,
                    becomes: r.get(7)?,
                    bytes: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(files)
    }
}

impl Lists {
    /// What lies beside the files of a title of a list: what goes with them, and what stays.
    pub fn beside(&self, id: i64, title_id: i64) -> TakeoverResult<Vec<Beside>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT path, becomes, size FROM takeover_list_entry
              WHERE list_id = ?1 AND title_id = ?2 AND video = 0 ORDER BY id",
        )?;
        let beside = stmt
            .query_map([id, title_id], |r| Ok(Beside { path: r.get(0)?, becomes: r.get(1)?, bytes: r.get(2)? }))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(beside)
    }
}

/// What a list is about, as it was before anything was taken over.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// Nothing waits for its takeover: the list is about everything.
    pub everything: bool,
    /// The items that are left alone.
    pub items: HashSet<i64>,
    /// Titles of which AlphaReign looks after nothing yet. Only these get the rules of their app.
    pub titles: HashSet<i64>,
    /// The one title it is about, when the Go is at a single one.
    pub only: Option<i64>,
}

impl Scope {
    pub fn of(db: &Db) -> TakeoverResult<Self> {
        let conn = db.read()?;
        let ids = |sql: &str| -> TakeoverResult<HashSet<i64>> {
            Ok(conn.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
        };
        let items = ids("SELECT item_id FROM hands_off")?;
        let titles = ids("SELECT title_id FROM hands_off_title")?;
        Ok(Self { everything: items.is_empty() && titles.is_empty(), items, titles, only: None })
    }

    /// Of one title.
    pub fn of_title(db: &Db, title_id: i64) -> TakeoverResult<Self> {
        let conn = db.read()?;
        let items = conn
            .prepare("SELECT h.item_id FROM hands_off h JOIN item i ON i.id = h.item_id WHERE i.title_id = ?1")?
            .query_map([title_id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let whole: bool =
            conn.query_row("SELECT EXISTS (SELECT 1 FROM hands_off_title WHERE title_id = ?1)", [title_id], |r| {
                r.get(0)
            })?;
        let titles = if whole { HashSet::from([title_id]) } else { HashSet::new() };
        Ok(Self { everything: false, items, titles, only: Some(title_id) })
    }

    fn has(&self, item_id: i64) -> bool {
        self.everything || self.items.contains(&item_id)
    }
}

/// An old app as it was read.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppRead {
    pub id: i64,
    pub kind: AppKind,
    pub name: String,
    pub rules: AppRules,
    pub titles: Vec<AppTitle>,
    /// Places in `titles` of those it looks after no more. `monitored` says there what it was when first asked.
    #[serde(default)]
    pub let_go: Vec<usize>,
}

/// AlphaReign's own services on one database: the real one, or a copy of it.
#[derive(Clone)]
pub struct Services {
    pub db: Db,
    pub jobs: Jobs,
    pub settings: Settings,
    pub catalog: Catalog,
    pub lifecycle: Lifecycle,
    pub importer: Importer,
    pub indexers: Indexers,
    pub rules: FileRules,
}

impl Services {
    /// On a database whose jobs nobody runs.
    pub fn without_workers(db: Db, data_dir: &Path, libraries: &Path) -> TakeoverResult<Self> {
        let settings = Settings::load(db.clone())?;
        let jobs = Jobs::new(db.clone(), 1);
        let catalog = Catalog::new(db.clone(), settings.clone(), data_dir).with_libraries_root(libraries.to_path_buf());
        let lifecycle = Lifecycle::new(db.clone(), settings.clone(), jobs.clone(), catalog.clone());
        let importer = Importer::new(db.clone(), jobs.clone(), catalog.clone(), lifecycle.clone());
        let indexers = Indexers::new(db.clone(), jobs.clone(), catalog.clone(), lifecycle.clone());
        let streaming = Streaming::new(db.clone(), settings.clone(), data_dir.to_path_buf(), Arc::new(|_| None));
        let rules = FileRules::new(db.clone(), jobs.clone(), lifecycle.clone(), indexers.clone(), streaming);
        Ok(Self { db, jobs, settings, catalog, lifecycle, importer, indexers, rules })
    }
}

/// What the takeover made of the rules.
pub struct TakenOver {
    pub rules: Vec<Rule>,
    /// Titles that were asked for because an app waits for them, each with the app.
    requested: HashMap<i64, String>,
    /// Names are AlphaReign's.
    names: bool,
    warnings: Vec<String>,
    /// With `Stage::Rules`: the items that stay left alone.
    pub stay: HashSet<i64>,
}

/// Which part of the takeover is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    All,
    /// The titles get their rules. They are still left alone; [`end_hands_off`] ends that.
    Rules,
    /// What the apps wait for is asked for.
    Asks,
}

/// Take the files over as it was chosen: titles get the rules of their app, nothing of `scope` is left alone any more,
/// and what an app waits for is asked for by `user`. Changes the database behind `services`, and no file. In this
/// order, so that no everyday rule meets a title without its own. Doing it once more changes nothing.
pub fn take_over(
    services: &Services,
    scope: &Scope,
    apps: &[AppRead],
    choices: &Choices,
    user: i64,
    stage: Stage,
) -> TakeoverResult<TakenOver> {
    let mut out = TakenOver {
        rules: Vec::new(),
        requested: HashMap::new(),
        names: true,
        warnings: Vec::new(),
        stay: HashSet::new(),
    };
    let side = |key: &str, beforehand: Side| choices.get(key).copied().unwrap_or(beforehand);
    // A title that two apps keep is the first one's.
    let mut taken: HashSet<i64> = HashSet::new();
    let mut by_app: Vec<(&AppRead, Vec<(&AppTitle, i64)>)> = Vec::new();
    for app in apps {
        let mut titles = Vec::new();
        for title in &app.titles {
            let ids = Ids { series: title.series, tmdb: title.tmdb, tvdb: title.tvdb, imdb: title.imdb.clone() };
            if let Some(id) = ar_sources::title_here(&services.catalog, &ids)?
                && scope.titles.contains(&id)
                && taken.insert(id)
            {
                titles.push((title, id));
            }
        }
        by_app.push((app, titles));
    }
    if stage != Stage::Asks {
        for (app, titles) in &by_app {
            profiles(services, app, titles, &side, &mut out.rules)?;
        }
        for (app, titles) in &by_app {
            others(services, app, titles, &mut out.rules)?;
        }
        if !scope.everything {
            // Before anything is asked for, so that what the library does not keep is not taken for it.
            let stay = just_in_time(services, scope, &side, &mut out.rules)?;
            if stage == Stage::Rules {
                out.stay = stay;
                return Ok(out);
            }
            end_hands_off(services, scope, &stay)?;
        }
    }
    for (app, titles) in &by_app {
        let let_go: HashSet<*const AppTitle> =
            app.let_go.iter().filter_map(|at| app.titles.get(*at)).map(std::ptr::from_ref).collect();
        let given_up = |title: &AppTitle| let_go.contains(&std::ptr::from_ref(title));
        let watched_over = titles.iter().filter(|(title, _)| title.monitored && !given_up(title)).count();
        if watched_over > 0 {
            out.warnings.push(format!(
                "{} still looks after {watched_over} of these titles, in the same folders. Nothing may be carried out while it does: both would change the same files.",
                app.name
            ));
        }
        let before = titles.iter().filter(|(title, _)| title.monitored && given_up(title)).count();
        wanted(services, app, titles, before, &side, user, &mut out)?;
    }
    // What is watched first: a show that was watched to its end closes its request, and then nobody would ask whether
    // its files go.
    let one = scope.only;
    services.lifecycle.settle_watched(one)?;
    services.lifecycle.top_up_all(one)?;
    let renames: Vec<String> = apps
        .iter()
        .map(|app| {
            let names = &app.rules.names;
            if names.renames {
                format!("{}: {}/{}", app.name, names.folder, names.file)
            } else {
                format!("{}: names stay as they came", app.name)
            }
        })
        .collect();
    let chosen = (!scope.everything).then(|| side("names", Side::Ours));
    out.names = chosen != Some(Side::Theirs);
    let (folder, file) =
        ar_import::library_name("Title (2020)", true, &[(1, 2, Some("Name".into()))], Some("WEB-1080p"), "mkv");
    out.rules.push(Rule {
        key: "names".into(),
        about: "Names of files and folders".into(),
        name: "All libraries".into(),
        verdict: if renames.is_empty() { "absent" } else { "differs" }.into(),
        theirs: (!renames.is_empty()).then(|| renames.join(". ")),
        ours: Some(format!("{folder}/{file}")),
        notes: vec![
            if scope.everything {
                "New files get these names. The ones that are there are renamed only when somebody asks for it in the library."
            } else {
                "With theirs, files keep the names they have. New ones get AlphaReign's."
            }
            .into(),
        ],
        chosen,
        titles: scope.titles.len(),
        deletes: None,
    });
    Ok(out)
}

type Pick<'a> = &'a dyn Fn(&str, Side) -> Side;

fn profiles(
    services: &Services,
    app: &AppRead,
    titles: &[(&AppTitle, i64)],
    side: Pick<'_>,
    rules: &mut Vec<Rule>,
) -> TakeoverResult<()> {
    let libraries: HashMap<i64, Library> = services.catalog.libraries()?.into_iter().map(|l| (l.id, l)).collect();
    for from in &app.rules.profiles {
        let of: Vec<i64> =
            titles.iter().filter(|(title, _)| title.profile_id == Some(from.id)).map(|(_, id)| *id).collect();
        if of.is_empty() {
            continue;
        }
        let here = services.catalog.quality_profiles()?;
        let formats = services.indexers.custom_formats()?;
        // The profiles these titles have now, by their library or their own.
        let mut ours: Vec<&QualityProfile> = Vec::new();
        for id in &of {
            let title = services.catalog.title(*id)?;
            let library = title.library_id.and_then(|id| libraries.get(&id)).map(|l| l.quality_profile_id);
            if let Some(profile) = title.quality_profile_id.or(library).and_then(|id| here.iter().find(|p| p.id == id))
                && !ours.iter().any(|known| known.id == profile.id)
            {
                ours.push(profile);
            }
        }
        let taken = rules::profile(app.kind, &app.rules, from);
        let same = !ours.is_empty() && ours.iter().all(|profile| taken.is(profile, &formats));
        let key = format!("profile:{}:{}", app.id, from.id);
        let possible = !same && !taken.profile.qualities.is_empty();
        let chosen = possible.then(|| side(&key, if taken.can_be_met() { Side::Theirs } else { Side::Ours }));
        if chosen == Some(Side::Theirs) {
            let id = keep_profile(services, &app.name, &taken, &here, &formats)?;
            for title in &of {
                services.catalog.set_title_quality_profile(*title, Some(id))?;
            }
        }
        rules.push(Rule {
            key,
            about: "Quality profile".into(),
            name: format!("{} ({})", from.name, app.name),
            theirs: Some(their_words(&taken, from)),
            ours: Some(ours.iter().map(|p| our_words(p)).collect::<Vec<_>>().join(" ")),
            verdict: if same { "same" } else { "differs" }.into(),
            notes: notes_of(&taken),
            chosen,
            titles: of.len(),
            deletes: None,
        });
    }
    Ok(())
}

fn their_words(taken: &Taken, from: &AppProfile) -> String {
    let input = &taken.profile;
    rules::in_words(&input.qualities, input.cutoff.as_deref(), from.upgrades, from.scores.len(), from.min_score)
}

fn our_words(profile: &QualityProfile) -> String {
    let scores = profile.format_scores.values().filter(|score| **score != 0).count();
    let (upgrades, least) = (profile.upgrades_allowed, profile.min_format_score);
    format!(
        "{}: {}",
        profile.name,
        rules::in_words(&profile.qualities, profile.cutoff.as_deref(), upgrades, scores, least)
    )
}

fn notes_of(taken: &Taken) -> Vec<String> {
    let mut notes: Vec<String> = taken.missing.iter().map(|what| format!("Not taken over: {what}.")).collect();
    notes.extend(taken.notes.iter().map(|note| format!("{note}.")));
    if !taken.can_be_met() && !taken.profile.qualities.is_empty() {
        notes.push(format!(
            "With what can be taken over, no release would reach the {} points it asks for, and nothing would be fetched.",
            taken.profile.min_format_score
        ));
    }
    notes
}

/// The profile of an app as a new one of AlphaReign. One that is there already is never changed; one that was made
/// so before is used again.
fn keep_profile(
    services: &Services,
    app: &str,
    taken: &Taken,
    here: &[QualityProfile],
    formats: &[CustomFormat],
) -> TakeoverResult<i64> {
    let complete = Taken { missing: Vec::new(), ..taken.clone() };
    let names = |name: &str| {
        let stem: String = format!("{} ({app})", name.trim()).chars().take(58).collect();
        (1..).map(move |n| if n == 1 { stem.clone() } else { format!("{stem} {n}") })
    };
    if let Some(known) = here.iter().find(|profile| {
        names(&taken.profile.name).next().is_some_and(|name| profile.name.eq_ignore_ascii_case(&name))
            && complete.is(profile, formats)
    }) {
        return Ok(known.id);
    }
    let mut scores = BTreeMap::new();
    for (format, score) in &taken.formats {
        let known = formats.iter().find(|f| f.conditions == format.conditions).map(|f| f.id);
        let id = match known {
            Some(id) => id,
            None => {
                let there = services.indexers.custom_formats()?;
                let free = |name: &String| !there.iter().any(|f| f.name.eq_ignore_ascii_case(name));
                let name = std::iter::once(format.name.trim().to_string())
                    .chain(names(&format.name))
                    .find(free)
                    .unwrap_or_default();
                services.indexers.save_custom_format(None, &CustomFormat { name, ..format.clone() })?.id
            }
        };
        scores.insert(id, *score);
    }
    let free = |name: &String| !here.iter().any(|p| p.name.eq_ignore_ascii_case(name));
    let name = names(&taken.profile.name).find(free).unwrap_or_default();
    let input = QualityProfileInput { name, format_scores: scores, ..taken.profile.clone() };
    Ok(services.catalog.save_quality_profile(None, &input)?.id)
}

/// Rules that can only be compared: sizes, folders, kinds of series, tags.
fn others(
    services: &Services,
    app: &AppRead,
    titles: &[(&AppTitle, i64)],
    rules: &mut Vec<Rule>,
) -> TakeoverResult<()> {
    if titles.is_empty() {
        return Ok(());
    }
    let mut push = |about: &str, theirs: String, ours: Option<String>, verdict: &str, titles: usize| {
        rules.push(Rule {
            key: format!("{}:{}", about.to_lowercase().replace(' ', "-"), app.id),
            about: about.into(),
            name: app.name.clone(),
            theirs: Some(theirs),
            ours,
            verdict: verdict.into(),
            notes: Vec::new(),
            chosen: None,
            titles,
            deletes: None,
        });
    };
    let limited: Vec<&ar_sources::AppSize> = app.rules.sizes.iter().filter(|s| s.max.is_some()).collect();
    let (setting, one) = match app.kind {
        AppKind::Radarr => ("releases.max_movie_gb", "movie"),
        _ => ("releases.max_episode_gb", "episode"),
    };
    let most = services.settings.get_int(setting);
    if !limited.is_empty() || most > 0 {
        let some: Vec<String> = limited
            .iter()
            .rev()
            .take(3)
            .map(|s| format!("{} at most {:.0} MB a minute", s.quality, s.max.unwrap_or_default()))
            .collect();
        let more = if limited.len() > 3 { format!(", and {} more", limited.len() - 3) } else { String::new() };
        push(
            "Size limits",
            if some.is_empty() { "No limit".into() } else { format!("{}{more}", some.join(", ")) },
            Some(if most > 0 { format!("One {one} at most {most} GB") } else { format!("No limit for one {one}") }),
            "differs",
            titles.len(),
        );
    }
    let mut folders: BTreeMap<String, (HashSet<String>, usize)> = BTreeMap::new();
    let libraries: HashMap<i64, Library> = services.catalog.libraries()?.into_iter().map(|l| (l.id, l)).collect();
    let (mut anime, mut tagged) = (0, 0);
    for (title, id) in titles {
        let library = services.catalog.title(*id)?.library_id.and_then(|id| libraries.get(&id));
        let root = title.root_folder.clone().unwrap_or_default();
        let folder = folders.entry(root).or_default();
        folder.1 += 1;
        folder.0.extend(library.map(|l| l.name.clone()));
        anime += usize::from(title.anime && library.is_some_and(|l| l.kind != "anime"));
        tagged += usize::from(!title.tags.is_empty());
    }
    for (root, (libraries, many)) in folders {
        let mut libraries: Vec<String> = libraries.into_iter().collect();
        libraries.sort();
        let verdict = if libraries.len() == 1 { "same" } else { "differs" };
        let ours = match libraries.len() {
            1 => format!("The library {}", libraries[0]),
            _ => format!("The libraries {}", libraries.join(", ")),
        };
        push("Root folder", root, Some(ours), verdict, many);
    }
    if anime > 0 {
        push(
            "Series type",
            format!(
                "{} of type anime",
                if anime == 1 { "1 series".into() } else { format!("{} series", thousands(anime as i64)) }
            ),
            Some("They are in a library for series. A library for anime has its own rules, such as the dub.".into()),
            "differs",
            anime,
        );
    }
    if tagged > 0 {
        let names: Vec<&str> = app.rules.tags.values().map(String::as_str).collect();
        push("Tags", names.join(", "), None, "absent", tagged);
    }
    Ok(())
}

/// Libraries that are just-in-time: what came with the import is kept, unless it was chosen otherwise. A title that
/// AlphaReign looked after before keeps its rules, so there the files that came stay left alone.
/// Returns the items that stay left alone.
fn just_in_time(
    services: &Services,
    scope: &Scope,
    side: Pick<'_>,
    rules: &mut Vec<Rule>,
) -> TakeoverResult<HashSet<i64>> {
    let mut stay = HashSet::new();
    let on = services.settings.get_bool("jit.enabled");
    let one = scope.only;
    let all: Vec<OfLibrary> = {
        let conn = services.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT t.library_id, t.id, i.id FROM item i JOIN title t ON t.id = i.title_id JOIN library l ON l.id = t.library_id
              WHERE coalesce(t.retention, l.retention) = 'jit' AND (?1 IS NULL OR t.id = ?1) ORDER BY i.id",
        )?;
        stmt.query_map([one], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
    };
    for library in services.catalog.libraries()? {
        let of_library = || all.iter().filter(|(l, _, item)| *l == library.id && scope.items.contains(item));
        let (whole, single): (Vec<&OfLibrary>, Vec<&OfLibrary>) =
            of_library().partition(|(_, title, _)| scope.titles.contains(title));
        let whole: HashSet<i64> = whole.into_iter().map(|(_, title, _)| *title).collect();
        let titles: HashSet<i64> = single.iter().map(|(_, title, _)| *title).chain(whole.iter().copied()).collect();
        if titles.is_empty() {
            continue;
        }
        let key = format!("{JIT}{}", library.id);
        // While just-in-time is switched off there is nothing to choose, and somebody may switch it on one day.
        let chosen = if on { side(&key, Side::Theirs) } else { Side::Theirs };
        if chosen == Side::Theirs {
            for title in &whole {
                services.catalog.set_title_retention(*title, Some("keep"))?;
            }
            if on {
                stay.extend(single.iter().map(|(.., item)| *item));
            }
        }
        if !on {
            continue;
        }
        rules.push(Rule {
            key,
            about: "Just-in-time".into(),
            name: library.name.clone(),
            theirs: Some("Files are kept".into()),
            ours: Some("A file is deleted once everybody who asked for it has watched it".into()),
            verdict: "differs".into(),
            notes: if single.is_empty() {
                vec![]
            } else {
                vec![format!(
                    "{} belong to titles that were just-in-time before. With theirs they stay left alone.",
                    counted(single.len(), "item")
                )]
            },
            chosen: Some(chosen),
            titles: titles.len(),
            deletes: None,
        });
    }
    Ok(stay)
}

/// From here on AlphaReign looks after the scope, but for `stay`. The mark of a library stays for good: a file there
/// that AlphaReign does not know is never written over.
pub fn end_hands_off(services: &Services, scope: &Scope, stay: &HashSet<i64>) -> TakeoverResult<()> {
    let mut conn = services.db.write();
    let tx = conn.transaction()?;
    for title in &scope.titles {
        tx.execute("DELETE FROM hands_off_title WHERE title_id = ?1", [title])?;
    }
    for item in scope.items.difference(stay) {
        tx.execute("DELETE FROM hands_off_item WHERE item_id = ?1", [item])?;
    }
    tx.commit()?;
    Ok(())
}

/// Library, title and item.
type OfLibrary = (i64, i64, i64);

/// The key of the rule of a just-in-time library begins so; its id follows.
const JIT: &str = "jit:";

/// What an app looks out for becomes requests.
fn wanted(
    services: &Services,
    app: &AppRead,
    titles: &[(&AppTitle, i64)],
    before: usize,
    side: Pick<'_>,
    user: i64,
    out: &mut TakenOver,
) -> TakeoverResult<()> {
    let looked_for: Vec<_> = titles.iter().filter(|(title, _)| title.monitored).collect();
    if titles.is_empty() {
        return Ok(());
    }
    let key = format!("wanted:{}", app.id);
    let chosen = (!looked_for.is_empty()).then(|| side(&key, Side::Theirs));
    let mut elsewhere = 0;
    if chosen == Some(Side::Theirs) {
        for (title, id) in &looked_for {
            if ar_sources::why_not_requested(&services.db, *id, title, &app.name)?.is_some() {
                elsewhere += 1;
                continue;
            }
            if ar_sources::request_from(&services.db, &services.lifecycle, *id, title, user)? {
                out.requested.insert(*id, app.name.clone());
            }
        }
    }
    let mut notes = Vec::new();
    if before > 0 {
        notes.push(format!(
            "{} looks after {before} of them no more. It did when AlphaReign first asked, and that holds.",
            app.name
        ));
    }
    if elsewhere > 0 {
        notes.push(format!(
            "{} not asked for: {} has files of it and none are in a folder AlphaReign sees.",
            counted(elsewhere, "title"),
            app.name
        ));
    }
    out.rules.push(Rule {
        key,
        about: "What is looked out for".into(),
        name: app.name.clone(),
        theirs: Some(format!(
            "{} of {}. What is missing of them is fetched, and new episodes too",
            looked_for.len(),
            counted(titles.len(), "title")
        )),
        ours: Some("Only what somebody asks for. Nobody has asked for these yet".into()),
        verdict: if looked_for.is_empty() { "same" } else { "differs" }.into(),
        notes,
        chosen,
        titles: looked_for.len(),
        deletes: None,
    });
    Ok(())
}

// ----- the files ------------------------------------------------------------------------------

/// A file of the scope, with every item it holds.
struct Held {
    library_id: i64,
    /// The library whose rules hold after the Go: where its title is then.
    governs: String,
    media_files: Vec<i64>,
    items: Vec<i64>,
    title_id: i64,
    title: String,
    library: String,
    label: String,
    path: String,
    bytes: i64,
    quality: Option<String>,
    movie: bool,
}

/// A line of the list before it is written down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub library: String,
    pub title_id: i64,
    pub title: String,
    pub media_file_id: Option<i64>,
    pub item_id: i64,
    pub label: String,
    pub what: What,
    pub rule: String,
    pub why: String,
    pub path: Option<String>,
    pub becomes: Option<String>,
    pub bytes: i64,
}

fn held(services: &Services, scope: &Scope, crossings: &Crossings) -> TakeoverResult<Vec<Held>> {
    let conn = services.db.read()?;
    let mut stmt = conn.prepare(
        "SELECT f.id, f.item_id, i.title_id, t.name, t.year, l.name, i.season_number, i.episode_number, f.path,
                f.size_bytes, f.quality, i.kind, f.library_id, coalesce(r.name, l.name)
           FROM media_file f JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
           JOIN library l ON l.id = f.library_id LEFT JOIN library r ON r.id = t.library_id
          WHERE f.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
          ORDER BY l.name, t.sort_name, t.id, i.season_number, i.episode_number, f.path",
    )?;
    let mut rows = stmt.query([])?;
    let mut files: Vec<Held> = Vec::new();
    let mut place: HashMap<(i64, String), usize> = HashMap::new();
    while let Some(r) = rows.next()? {
        let (id, item, season, number): (i64, i64, Option<i64>, Option<i64>) =
            (r.get(0)?, r.get(1)?, r.get(6)?, r.get(7)?);
        if !scope.has(item) {
            continue;
        }
        let (mut path, mut library_id, mut library): (String, i64, String) = (r.get(8)?, r.get(12)?, r.get(5)?);
        let title_id: i64 = r.get(2)?;
        // In this database it is where the Go brings it. It is shown where it is.
        if let (Some(now), Some(crossing)) = (crossings.paths.get(&id), crossings.titles.get(&title_id)) {
            (path, library_id, library) = (now.clone(), crossing.from, crossing.from_name.clone());
        }
        let of_episode = code(season.zip(number));
        // Two episodes in one file are one file.
        if let Some(known) = place.get(&(library_id, path.clone())) {
            let file = &mut files[*known];
            file.media_files.push(id);
            file.items.push(item);
            file.label = format!("{}, {of_episode}", file.label);
            continue;
        }
        place.insert((library_id, path.clone()), files.len());
        let movie = r.get::<_, String>(11)? == "movie";
        let title = label(&r.get::<_, String>(3)?, r.get(4)?);
        files.push(Held {
            library_id,
            governs: r.get(13)?,
            media_files: vec![id],
            items: vec![item],
            title_id,
            label: if movie { title.clone() } else { of_episode },
            title,
            library,
            path,
            bytes: r.get(9)?,
            quality: r.get(10)?,
            movie,
        });
    }
    Ok(files)
}

/// What AlphaReign does with the files of `scope`, as its own functions say. They change nothing.
pub fn lines(
    services: &Services,
    scope: &Scope,
    over: &TakenOver,
    crossings: &Crossings,
    whose: Option<&mut Whose>,
    step: Step<'_>,
) -> TakeoverResult<(Vec<Line>, Facts)> {
    let files = held(services, scope, crossings)?;
    let mut by_item: HashMap<i64, usize> = HashMap::new();
    for (at, file) in files.iter().enumerate() {
        by_item.extend(file.items.iter().map(|item| (*item, at)));
    }
    let by_media: HashMap<i64, usize> =
        files.iter().enumerate().flat_map(|(at, file)| file.media_files.iter().map(move |id| (*id, at))).collect();
    let mut of_file: Vec<Vec<Line>> = files.iter().map(|_| Vec::new()).collect();
    let line = |at: usize, what: What, rule: &str, why: String| {
        let file = &files[at];
        Line {
            library: file.library.clone(),
            title_id: file.title_id,
            title: file.title.clone(),
            media_file_id: file.media_files.first().copied(),
            item_id: file.items[0],
            label: file.label.clone(),
            what,
            rule: rule.to_string(),
            why,
            path: Some(file.path.clone()),
            becomes: None,
            bytes: file.bytes,
        }
    };

    step("Looking for what would be deleted")?;
    for (item, rule, why) in deleted(services)? {
        if let Some(at) = by_item.get(&item)
            && of_file[*at].is_empty()
        {
            of_file[*at].push(line(*at, What::Deleted, rule, why.to_string()));
        }
    }

    step("Looking for what would be renamed")?;
    let mut facts = Facts::default();
    let mut by_title: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut titles: Vec<i64> = Vec::new();
    for (at, file) in files.iter().enumerate() {
        let of_title = by_title.entry(file.title_id).or_default();
        if of_title.is_empty() {
            titles.push(file.title_id);
        }
        of_title.push(at);
    }
    let mut plans = HashMap::new();
    let mut whose = whose;
    for title in titles {
        let mine: Vec<&Held> = by_title[&title].iter().map(|at| &files[*at]).collect();
        let crossing = crossings.titles.get(&title);
        if let Some(crossing) = crossing.filter(|crossing| crossing.moves.held.is_none()) {
            facts.titles.push(TitleMoves {
                title_id: title,
                library_id: crossing.from,
                title: mine[0].title.clone(),
                moves: crossing.moves.clone(),
            });
            continue;
        }
        // One that was to go into another library and cannot stays just as it is.
        let plan = if over.names && crossing.is_none() { Some(services.importer.rename_plan(title)?) } else { None };
        if let Some(whose) = whose.as_deref_mut() {
            let goes = by_title[&title].iter().filter(|at| !of_file[**at].is_empty()).map(|at| files[*at].path.clone());
            let of = moves_of(services, whose, title, &mine, plan.as_ref(), &goes.collect())?;
            facts.titles.push(TitleMoves {
                title_id: title,
                library_id: mine[0].library_id,
                title: mine[0].title.clone(),
                moves: of,
            });
        }
        if let Some(plan) = plan.filter(|plan| !plan.steps.is_empty()) {
            plans.insert(title, plan);
        }
    }
    let moved: HashMap<i64, &Moves> = facts.titles.iter().map(|of| (of.title_id, &of.moves)).collect();
    // A file that is deleted later goes along when its folder gets another name for the others in it.
    for (at, file) in files.iter().enumerate() {
        let Some(line) = of_file[at].first_mut() else { continue };
        let after = moved.get(&file.title_id).map_or(file.path.as_str(), |moves| moves.after(&file.path));
        if crossings.into(file.title_id).is_some() {
            line.becomes = Some(after.to_string());
            line.why += &format!(" Until then it is in the library {}.", file.governs);
        } else if after != file.path {
            line.becomes = Some(after.to_string());
            line.why += " Until then it goes along with its folder.";
        }
    }
    let mut held_back = HashMap::new();
    for (at, file) in files.iter().enumerate().filter(|(at, _)| of_file[*at].is_empty()).collect::<Vec<_>>() {
        let Some(crossing) = crossings.titles.get(&file.title_id) else { continue };
        if let Some(why) = &crossing.moves.held {
            held_back.insert(at, ("into", format!("It stays in the library {}. {why}", crossing.from_name)));
            continue;
        }
        let after = crossing.moves.after(&file.path);
        let names = if over.names { ", with AlphaReign's names" } else { "" };
        let why = format!("Its folder goes into the library {}{names}.", crossing.into_name);
        let line = Line { becomes: Some(after.to_string()), ..line(at, What::Moved, "into", why) };
        of_file[at].push(line);
    }
    for (at, file) in files.iter().enumerate() {
        let Some(plan) = plans.get(&file.title_id).filter(|_| of_file[at].is_empty()) else { continue };
        let (mut after, mut problem) = plan.path_after(&file.path);
        if let Some(moves) = moved.get(&file.title_id) {
            after = moves.after(&file.path).to_string();
            problem = moves.held.as_deref().or(problem);
        }
        if let Some(problem) = problem {
            held_back.insert(at, ("names", format!("It keeps its name. {problem}")));
        }
        if after == file.path {
            continue;
        }
        let folder = |path: &str| path.rsplit_once('/').map(|(folder, _)| folder.to_string());
        let what = if folder(&after) == folder(&file.path) { What::Renamed } else { What::Moved };
        let why = match problem {
            Some(problem) => format!("Its folder gets AlphaReign's name. The file keeps its own: {problem}"),
            None => "AlphaReign has one way of naming files and folders.".to_string(),
        };
        let line = Line { becomes: Some(after), ..line(at, what, "names", why) };
        of_file[at].push(line);
    }

    step("Looking for what would be converted")?;
    for (media_file, needed) in services.importer.would_convert()? {
        let Some(at) = by_media.get(&media_file).copied() else { continue };
        if of_file[at].iter().any(|l| matches!(l.what, What::Deleted | What::Converted)) {
            continue;
        }
        let library = &files[at].governs;
        let why = match needed {
            Some(needed) => format!("The library {library} converts its files: {}.", changes(needed)),
            None => {
                format!("The library {library} converts its files. Nobody has read this one yet; it may need nothing.")
            }
        };
        let line = line(at, What::Converted, "convert", why);
        of_file[at].push(line);
    }

    step("Looking for what would be looked for in better quality")?;
    let at_night = services.settings.get_bool("nightly.enabled") && services.settings.get_bool("nightly.files");
    facts.at_night = at_night;
    let mut said: HashMap<i64, String> = HashMap::new();
    for (item, wish) in services.rules.files_to_better()? {
        // By day only these two are looked for.
        if !at_night && !matches!(wish, Wish::Quality | Wish::Group) {
            continue;
        }
        let Some(at) = by_item.get(&item).copied() else { continue };
        if of_file[at].iter().any(|l| matches!(l.what, What::Deleted | What::Better)) {
            continue;
        }
        let file = &files[at];
        let (rule, why) = match wish {
            Wish::Quality => {
                let wants = match said.get(&file.title_id) {
                    Some(wants) => wants.clone(),
                    None => {
                        let wants = wants_quality(services, file.title_id)?;
                        said.insert(file.title_id, wants.clone());
                        wants
                    }
                };
                let is = match &file.quality {
                    Some(quality) => format!("This is {quality}."),
                    None => "The quality of this one is not known yet.".into(),
                };
                ("quality", format!("{wants} {is}"))
            }
            Wish::Dub => ("dub", "Its title wants the dub beside the original sound, and the file has none.".into()),
            Wish::Reported => (
                "reported",
                "Somebody reported a problem with it. Another release takes its place when there is one.".into(),
            ),
            Wish::Codec => (
                "codec",
                "It has the dub, in AV1, which most Apple TVs cannot play. A release in H.265 or H.264 takes its place when there is one."
                    .into(),
            ),
            Wish::Words => (
                "words",
                "Its release has nothing of what its title or library prefers, or lacks what it requires.".into(),
            ),
            Wish::Group => {
                ("group", "Its library keeps a season to one release group, and this is from another.".into())
            }
        };
        let line = line(at, What::Better, rule, why);
        of_file[at].push(line);
    }
    facts.better_bytes = more_bytes(&files, &of_file);

    // Of a just-in-time title of AlphaReign's own, when theirs holds.
    let still = Scope::of(&services.db)?.items;
    for (at, lines) in of_file.iter_mut().enumerate().filter(|(_, lines)| lines.is_empty()) {
        let (rule, why) = match held_back.remove(&at) {
            Some(held) => held,
            None if files[at].items.iter().any(|item| still.contains(item)) => (
                "jit",
                "It stays left alone: its title is just-in-time, and the file would go once it was watched."
                    .to_string(),
            ),
            None => ("none", "No rule asks for anything else.".to_string()),
        };
        lines.push(line(at, What::Stays, rule, why));
    }
    facts.files = Sum { files: files.len(), bytes: files.iter().map(|f| f.bytes).sum() };
    facts.unread = unread(services, &files)?;

    step("Looking for what would be fetched")?;
    let mut all: Vec<Line> = of_file.into_iter().flatten().collect();
    let fetched = fetched(services, scope, over)?;
    let large = |movie: bool| typical(files.iter().filter(|f| f.movie == movie).map(|f| f.bytes));
    let (movie, episode) = (large(true), large(false));
    facts.fetched_bytes =
        fetched.iter().map(|(_, is_movie)| if *is_movie { movie } else { episode }).sum::<Option<i64>>();
    all.extend(fetched.into_iter().map(|(line, _)| line));
    // What is fetched stands with its title.
    all.sort_by_cached_key(|l| (l.library.to_lowercase(), l.title.to_lowercase(), l.title_id));
    Ok((all, facts))
}

/// A title with files, and what happens on the disk.
#[derive(Debug)]
struct TitleMoves {
    title_id: i64,
    library_id: i64,
    title: String,
    moves: Moves,
}

/// Numbers that the lines do not say.
#[derive(Debug, Default)]
pub struct Facts {
    /// None when the list is only for looking.
    titles: Vec<TitleMoves>,
    files: Sum,
    at_night: bool,
    unread: usize,
    fetched_bytes: Option<i64>,
    better_bytes: Option<i64>,
}

/// Says what is being done; fails when somebody stopped it.
pub type Step<'a> = &'a dyn Fn(&str) -> TakeoverResult<()>;

/// The items whose files go, each with the rule.
fn deleted(services: &Services) -> TakeoverResult<Vec<(i64, &'static str, &'static str)>> {
    use ar_lifecycle::WatchedFate;
    let watched = services.lifecycle.goes_when_watched()?;
    let gone: HashSet<i64> = watched.iter().map(|(item, _)| *item).collect();
    let mut freed = 0;
    for item in &gone {
        freed += services.db.read()?.query_row(
            "SELECT coalesce(sum(size_bytes), 0) FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL",
            [item],
            |r| r.get::<_, i64>(0),
        )?;
    }
    let mut out: Vec<(i64, &str, &str)> = watched
        .into_iter()
        .map(|(item, fate)| {
            let why = match fate {
                WatchedFate::Waits => {
                    "Everybody who asked for it has watched it, and its library is just-in-time. It goes when the delay is over, or its season is watched."
                }
                _ => "Everybody who asked for it has watched it, and its library is just-in-time.",
            };
            (item, "jit", why)
        })
        .collect();
    for item in services.lifecycle.goes_for_room(&gone, freed.max(0) as u64)? {
        out.push((
            item,
            "room",
            "The disk is too full, or the libraries are over their limit, and nobody asks for it any more.",
        ));
    }
    Ok(out)
}

fn changes(needed: Needed) -> String {
    let parts: Vec<&str> =
        [(needed.video, "the picture"), (needed.audio, "the sound"), (needed.container, "the file type")]
            .into_iter()
            .filter_map(|(yes, what)| yes.then_some(what))
            .collect();
    parts.join(", ")
}

/// "The quality profile HD looks for better up to WEB-1080p."
fn wants_quality(services: &Services, title_id: i64) -> TakeoverResult<String> {
    let title = services.catalog.title(title_id)?;
    let id = match (title.quality_profile_id, title.library_id) {
        (Some(id), _) => id,
        (None, Some(library)) => services.catalog.library(library)?.quality_profile_id,
        (None, None) => return Ok(String::new()),
    };
    let profile = services.catalog.quality_profile(id)?;
    let up_to = profile.cutoff.as_ref().or(profile.qualities.first()).cloned().unwrap_or_default();
    Ok(format!("The quality profile {} looks for better ones up to {up_to}.", profile.name))
}

/// The size in the middle of some files.
fn typical(sizes: impl Iterator<Item = i64>) -> Option<i64> {
    let mut sizes: Vec<i64> = sizes.filter(|size| *size > 0).collect();
    sizes.sort_unstable();
    sizes.get(sizes.len() / 2).copied()
}

/// How much more the better files take, when each becomes as large as the files that need none are in the middle.
fn more_bytes(files: &[Held], lines: &[Vec<Line>]) -> Option<i64> {
    let better = |at: usize| lines[at].iter().any(|l| l.what == What::Better);
    let mut more = 0;
    for movie in [true, false] {
        let of_kind = || files.iter().enumerate().filter(move |(_, f)| f.movie == movie);
        if !of_kind().any(|(at, _)| better(at)) {
            continue;
        }
        let good = typical(of_kind().filter(|(at, _)| !better(*at)).map(|(_, f)| f.bytes))?;
        more += of_kind().filter(|(at, _)| better(*at)).map(|(_, f)| (good - f.bytes).max(0)).sum::<i64>();
    }
    Some(more)
}

/// Files whose sound and picture nobody has read yet.
fn unread(services: &Services, files: &[Held]) -> TakeoverResult<usize> {
    let conn = services.db.read()?;
    let read: HashSet<i64> = conn
        .prepare("SELECT media_file_id FROM media_facts")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(files.iter().filter(|file| !file.media_files.iter().any(|id| read.contains(id))).count())
}

/// What is missing and looked for, each with whether it is a film.
fn fetched(services: &Services, scope: &Scope, over: &TakenOver) -> TakeoverResult<Vec<(Line, bool)>> {
    let mut out = Vec::new();
    for item in services.rules.missing()? {
        if !scope.has(item) {
            continue;
        }
        let asks: Option<String> = match services.lifecycle.owner_of(item)? {
            None => None,
            Some((_, user)) => services
                .db
                .read()?
                .query_row("SELECT username FROM user WHERE id = ?1", [user], |r| r.get(0))
                .optional()?,
        };
        let conn = services.db.read()?;
        let row = conn.query_row(
            "SELECT i.title_id, t.name, t.year, l.name, i.season_number, i.episode_number, i.name, i.kind
               FROM item i JOIN title t ON t.id = i.title_id JOIN library l ON l.id = t.library_id WHERE i.id = ?1",
            [item],
            |r| {
                let season: Option<(i64, i64)> = r.get::<_, Option<i64>>(4)?.zip(r.get::<_, Option<i64>>(5)?);
                let (title_id, title) = (r.get(0)?, label(&r.get::<_, String>(1)?, r.get(2)?));
                let (why, rule) = match (over.requested.get(&title_id), asks) {
                    (Some(app), _) => (format!("{app} waits for it, and it is not there."), "wanted"),
                    (None, Some(name)) => (format!("{name} asked for it, and it is not there."), "request"),
                    (None, None) => ("It is looked for, and it is not there.".to_string(), "request"),
                };
                let movie = r.get::<_, String>(7)? == "movie";
                let name: Option<String> = r.get(6)?;
                let of_item = if movie {
                    title.clone()
                } else {
                    format!("{} {}", code(season), name.unwrap_or_default()).trim().to_string()
                };
                let line = Line {
                    library: r.get(3)?,
                    title_id,
                    title,
                    media_file_id: None,
                    item_id: item,
                    label: of_item,
                    what: What::Fetched,
                    rule: rule.into(),
                    why,
                    path: None,
                    becomes: None,
                    bytes: 0,
                };
                Ok((line, movie))
            },
        );
        out.extend(row.optional()?);
    }
    Ok(out)
}

// ----- making it ------------------------------------------------------------------------------

/// Makes the lists.
#[derive(Clone)]
pub struct ListMaker {
    db: Db,
    connections: Connections,
    data_dir: PathBuf,
    libraries: PathBuf,
    way: into::WayOf,
    room: into::Room,
}

/// The copy of the database, gone when the list is made or given up.
struct Copy(PathBuf);

impl Copy {
    fn of(db: &Db, data_dir: &Path) -> TakeoverResult<Self> {
        let copy = Self(data_dir.join(COPY));
        copy.remove();
        db.copy_closed(&copy.0)?;
        Ok(copy)
    }

    /// The same once more, while nobody has it open.
    fn again(&self, data_dir: &Path) -> TakeoverResult<Self> {
        let copy = Self(data_dir.join(SECOND_COPY));
        copy.remove();
        ar_db::closed::copy_file(&self.0, &copy.0).map_err(DbError::from)?;
        Ok(copy)
    }

    fn services(&self, data_dir: &Path, libraries: &Path) -> TakeoverResult<Services> {
        let db = Db::open(&self.0)?;
        // It is thrown away: nothing waits for the disk.
        db.write().execute_batch("PRAGMA synchronous = OFF")?;
        Services::without_workers(db, data_dir, libraries)
    }

    fn remove(&self) {
        for ending in ["", "-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(format!("{}{ending}", self.0.display()));
        }
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        self.remove();
    }
}

impl ListMaker {
    pub fn new(db: Db, data_dir: &Path, libraries: &Path) -> Self {
        // One that a stop of the server left.
        for name in [COPY, SECOND_COPY] {
            Copy(data_dir.join(name)).remove();
        }
        let connections = Connections::new(db.clone());
        Self {
            db,
            connections,
            data_dir: data_dir.to_path_buf(),
            libraries: libraries.to_path_buf(),
            way: Arc::new(into::way),
            room: Arc::new(crate::hands::room),
        }
    }

    /// For tests: as if the folders were on other disks.
    pub fn with_disks(mut self, way: into::WayOf, room: into::Room) -> Self {
        (self.way, self.room) = (way, room);
        self
    }

    /// The work of the job.
    pub async fn work(&self, id: i64) -> TakeoverResult<List> {
        let lists = Lists::new(self.db.clone());
        let list = lists.get(id)?;
        if list.state != "making" {
            return Ok(list);
        }
        if let Err(error) = self.make(id, &list.choices, &list.into).await
            && !matches!(error, TakeoverError::ByHand)
        {
            tracing::warn!(list = id, %error, "the list of the takeover could not be made");
            self.db.write().execute(
                "UPDATE takeover_list SET state = 'failed', error = ?2, step = NULL, finished_at = ?3
                  WHERE id = ?1 AND state = 'making'",
                params![id, error.to_string(), now()],
            )?;
        }
        lists.get(id)
    }

    fn step(&self, id: i64, what: &str) -> TakeoverResult<()> {
        let sql = "UPDATE takeover_list SET step = ?2 WHERE id = ?1 AND state = 'making'";
        if self.db.write().execute(sql, params![id, what])? == 0 { Err(TakeoverError::ByHand) } else { Ok(()) }
    }

    /// Whether a title or a library is just-in-time at all.
    fn may_delete(&self) -> TakeoverResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM library WHERE retention = 'jit') OR EXISTS (SELECT 1 FROM title WHERE retention = 'jit')",
            [],
            |r| r.get(0),
        )?)
    }

    async fn make(&self, id: i64, choices: &Choices, into: &Into) -> TakeoverResult<()> {
        let scope = Scope::of(&self.db)?;
        let (mut apps, mut warnings) = (Vec::new(), Vec::new());
        // Once the takeover is over, nobody asks the old apps any more.
        for source in self.connections.list()?.into_iter().filter(|_| !scope.everything) {
            let Some(kind @ (AppKind::Sonarr | AppKind::Radarr)) = AppKind::parse(&source.kind) else { continue };
            self.step(id, &format!("Reading the rules of {}", source.name))?;
            match source.client()?.rules().await {
                Ok((rules, titles)) => {
                    let read = AppRead { id: source.id, kind, name: source.name, rules, titles, let_go: Vec::new() };
                    apps.push(crate::apps::remember(&self.db, read)?);
                }
                Err(error) => match crate::apps::remembered(&self.db, source.id)? {
                    Some((at, read)) => {
                        warnings.push(format!(
                            "{} does not answer ({error}). This list goes by what it said on {}.",
                            source.name,
                            day(&self.db, at)?
                        ));
                        apps.push(read);
                    }
                    None => warnings.push(format!(
                    "{} did not say its rules ({error}). They are not in this list: its titles have AlphaReign's rules here, and nothing is asked for that it waits for.",
                    source.name
                    )),
                },
            }
        }
        let (maker, choices, into) = (self.clone(), choices.clone(), into.clone());
        let made =
            tokio::task::spawn_blocking(move || maker.decide(id, &scope, &apps, (&choices, &into), warnings)).await;
        made.map_err(|error| TakeoverError::Stopped(format!("It broke off: {error}")))?
    }

    fn decide(
        &self,
        id: i64,
        scope: &Scope,
        apps: &[AppRead],
        (choices, into): (&Choices, &Into),
        warnings: Vec<String>,
    ) -> TakeoverResult<()> {
        let user: Option<i64> =
            self.db.read()?.query_row("SELECT user_id FROM takeover_list WHERE id = ?1", [id], |r| r.get(0))?;
        let user = user.ok_or(TakeoverError::NotFound("The person who asked for the list"))?;
        self.step(id, "Copying the database")?;
        let copy = Copy::of(&self.db, &self.data_dir)?;
        let step = |what: &str| self.step(id, what);
        let rules;
        let crossings;
        let jit = !scope.everything && self.may_delete()?;
        let second = jit.then(|| copy.again(&self.data_dir)).transpose()?;
        let (lines, mut summary, titles) = {
            let services = copy.services(&self.data_dir, &self.libraries)?;
            rules = crate::apps::standing(&services.db, &services.settings)?;
            let mut whose = None;
            crossings = if scope.everything {
                Crossings::default()
            } else {
                let libraries = services.catalog.libraries()?;
                let into = &into::still(&libraries, into);
                into::check(&services.db, &libraries, into)?;
                step("Looking where the files of the old folders go")?;
                let names = choices.get("names") != Some(&Side::Theirs);
                let whose = whose.insert(Whose::read(&services.db)?);
                into::cross(&services, scope, whose, into, names, &self.way, &self.room)?
            };
            what_if(&services, scope, apps, (choices, user), warnings, (&crossings, whose.as_mut()), &step)?
        };
        drop(copy);
        if let Some(second) = second {
            self.step(id, "Counting what just-in-time would delete")?;
            let services = second.services(&self.data_dir, &self.libraries)?;
            into::move_all(&services.db, &crossings)?;
            would_delete(&services, scope, apps, choices, user, &crossings, &mut summary.rules)?;
        }
        self.step(id, "Writing the list down")?;
        for some in lines.chunks(1000) {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO takeover_list_file
                            (list_id, library, title_id, title, media_file_id, label, what, rule, why, path, becomes, bytes, item_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                )?;
                for l in some {
                    stmt.execute(params![
                        id,
                        l.library,
                        l.title_id,
                        l.title,
                        l.media_file_id,
                        l.label,
                        l.what.as_str(),
                        l.rule,
                        l.why,
                        l.path,
                        l.becomes,
                        l.bytes,
                        l.item_id
                    ])?;
                }
            }
            tx.commit()?;
        }
        if !scope.everything {
            self.write_moves(id, scope, &titles, &crossings)?;
        }
        self.db.write().execute(
            "UPDATE takeover_list SET state = 'ready', step = NULL, finished_at = ?2, summary = ?3, apps = ?4, rules = ?5
              WHERE id = ?1 AND state = 'making'",
            params![
                id,
                now(),
                serde_json::to_string(&summary).unwrap_or_default(),
                serde_json::to_string(apps).unwrap_or_default(),
                serde_json::to_string(&rules).unwrap_or_default()
            ],
        )?;
        Ok(())
    }

    /// What lies in the folders of each title, and the steps the Go takes.
    fn write_moves(&self, id: i64, scope: &Scope, titles: &[TitleMoves], crossings: &Crossings) -> TakeoverResult<()> {
        for some in titles.chunks(50) {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            {
                let mut title = tx.prepare(
                    "INSERT INTO takeover_list_title (list_id, title_id, library_id, title, folders, into_library)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?;
                let mut entry = tx.prepare(
                    "INSERT INTO takeover_list_entry (list_id, title_id, path, becomes, size, modified, video)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?;
                let mut step = tx.prepare(
                    "INSERT INTO takeover_list_step (list_id, title_id, kind, path, becomes, copies, size, modified, there)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )?;
                for TitleMoves { title_id, library_id, title: name, moves } in some {
                    let folders = serde_json::to_string(&moves.folders).unwrap_or_default();
                    title.execute(params![id, title_id, library_id, name, folders, crossings.into(*title_id)])?;
                    for e in &moves.entries {
                        entry.execute(params![id, title_id, e.path, e.becomes, e.size, e.modified, e.video])?;
                    }
                    for s in &moves.steps {
                        let kind = if s.folder { "folder" } else { "file" };
                        step.execute(params![
                            id, title_id, kind, s.path, s.becomes, s.copies, s.size, s.modified, s.there
                        ])?;
                    }
                }
            }
            tx.commit()?;
        }
        // Those without a file: only their rules change, and what is missing is asked for.
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        for title in &scope.titles {
            tx.execute(
                "INSERT OR IGNORE INTO takeover_list_title (list_id, title_id, library_id, title, into_library)
                 SELECT ?1, id, library_id, name || CASE WHEN year IS NULL THEN '' ELSE ' (' || year || ')' END, ?3
                   FROM title WHERE id = ?2",
                params![id, title, crossings.into(*title)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// A day in words that everybody reads the same.
fn day(db: &Db, at: i64) -> TakeoverResult<String> {
    Ok(db.read()?.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [at], |r| r.get(0))?)
}

/// What happens on the disk with the files of a title.
fn moves_of(
    services: &Services,
    whose: &mut Whose,
    title: i64,
    files: &[&Held],
    plan: Option<&RenamePlan>,
    goes: &HashSet<String>,
) -> TakeoverResult<Moves> {
    let library = services.catalog.library(files[0].library_id)?;
    let root = services.catalog.library_path(&library);
    let videos: BTreeSet<String> = files.iter().map(|file| file.path.clone()).collect();
    let (mut elsewhere, mut others) = (false, false);
    {
        let conn = services.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT f.library_id, f.path FROM media_file f JOIN item i ON i.id = f.item_id
              WHERE i.title_id = ?1 AND f.deleted_at IS NULL",
        )?;
        let mut rows = stmt.query([title])?;
        while let Some(r) = rows.next()? {
            elsewhere |= r.get::<_, i64>(0)? != library.id;
            others |= !videos.contains(&r.get::<_, String>(1)?);
        }
    }
    // Files that AlphaReign looked after before stay where they are, so the folder cannot move as a whole.
    let single = plan.filter(|_| others).map(|plan| RenamePlan {
        steps: videos
            .iter()
            .filter_map(|path| {
                let (to, problem) = plan.path_after(path);
                (to != *path && problem.is_none()).then(|| RenameStep {
                    kind: "file",
                    from: path.clone(),
                    to,
                    problem: None,
                })
            })
            .collect(),
        ..plan.clone()
    });
    let plan = single.as_ref().or(plan).filter(|_| !elsewhere);
    Ok(moves::steps(whose, &root, library.id, title, &videos, plan, goes))
}

/// Take over on a copy, and say what follows.
fn what_if(
    services: &Services,
    scope: &Scope,
    apps: &[AppRead],
    (choices, user): (&Choices, i64),
    mut warnings: Vec<String>,
    (crossings, whose): (&Crossings, Option<&mut Whose>),
    step: Step<'_>,
) -> TakeoverResult<(Vec<Line>, Summary, Vec<TitleMoves>)> {
    step("Comparing the rules")?;
    let mut over = take_over(services, scope, apps, choices, user, Stage::All)?;
    let (lines, facts) = lines(services, scope, &over, crossings, whose, step)?;
    warnings.append(&mut over.warnings);
    if facts.unread > 0 {
        warnings.push(format!(
            "{} {} not been read yet. Whether a dub is missing, or something has to be converted, shows only then. AlphaReign reads them bit by bit; a list made later knows more.",
            counted(facts.unread, "file"),
            if facts.unread == 1 { "has" } else { "have" }
        ));
    }
    if services.lifecycle.space_needed()? > 0 {
        warnings.push(
            "The libraries are over the room that is set for them, or the disk is too full. Files of just-in-time titles that AlphaReign looks after already may go earlier because of that. The settings say how much room there is."
                .into(),
        );
    }
    let mut counts: BTreeMap<String, Sum> = BTreeMap::new();
    for line in &lines {
        let sum = counts.entry(line.what.as_str().to_string()).or_default();
        sum.files += 1;
        sum.bytes += line.bytes;
    }
    let better = counts.get("better").map_or(0, |sum| sum.files);
    let search = search(services, better, facts.at_night)?;
    let titles: HashSet<i64> = lines.iter().map(|l| l.title_id).collect();
    let mut rules = over.rules;
    rules.extend(only_ours(services, scope)?);
    Ok((
        lines,
        Summary {
            only_looking: scope.everything,
            titles: titles.len(),
            files: facts.files,
            counts,
            fetched_bytes: facts.fetched_bytes,
            better_bytes: facts.better_bytes,
            search,
            warnings,
            rules,
            folders: crossings.folders.clone(),
            copies: crossings.copies.clone(),
        },
        facts.titles,
    ))
}

/// For each just-in-time library, how many files go at once when it is chosen: taken over once more, on a copy of its own.
fn would_delete(
    services: &Services,
    scope: &Scope,
    apps: &[AppRead],
    choices: &Choices,
    user: i64,
    crossings: &Crossings,
    rules: &mut [Rule],
) -> TakeoverResult<()> {
    let keys = rules.iter().filter(|rule| rule.key.starts_with(JIT)).map(|rule| (rule.key.clone(), Side::Ours));
    let choices: Choices = choices.clone().into_iter().chain(keys).collect();
    take_over(services, scope, apps, &choices, user, Stage::All)?;
    let gone: HashSet<i64> = deleted(services)?.into_iter().map(|(item, ..)| item).collect();
    let mut by_library: HashMap<String, (usize, i64)> = HashMap::new();
    for file in held(services, scope, crossings)?.into_iter().filter(|f| f.items.iter().any(|item| gone.contains(item)))
    {
        let sum = by_library.entry(file.governs).or_default();
        sum.0 += 1;
        sum.1 += file.bytes;
    }
    for rule in rules.iter_mut().filter(|rule| rule.key.starts_with(JIT)) {
        rule.deletes = Some(by_library.get(&rule.name).copied().unwrap_or_default());
    }
    Ok(())
}

/// How long it takes to look for so many better files.
fn search(services: &Services, files: usize, at_night: bool) -> TakeoverResult<Search> {
    let up = |many: i64| (files as i64 + many - 1) / many;
    if !at_night {
        let a_day = ar_indexers::UPGRADES_A_RUN * 86_400 / ar_indexers::UPGRADES_EVERY_SECS;
        let asked = services.indexers.calls_a_night()?.is_some();
        return Ok(Search { files, nights: asked.then(|| up(a_day)), most_files: a_day, ..Default::default() });
    }
    let most_files = services.settings.get_int("nightly.most_files").max(1);
    let most_calls = services.indexers.calls_a_night()?;
    Ok(Search {
        files,
        at_night,
        most_files,
        most_calls: most_calls.unwrap_or(0),
        nights: most_calls.filter(|calls| *calls > 0).map(|calls| up(most_files.min(calls))),
    })
}

/// What only AlphaReign has, and what it does with these files.
fn only_ours(services: &Services, scope: &Scope) -> TakeoverResult<Vec<Rule>> {
    let mut out = Vec::new();
    let mut push = |key: &str, about: &str, name: &str, ours: String, notes: Vec<String>| {
        out.push(Rule {
            key: key.into(),
            about: about.into(),
            name: name.into(),
            theirs: None,
            ours: Some(ours),
            verdict: "absent".into(),
            notes,
            chosen: None,
            titles: 0,
            deletes: None,
        });
    };
    let settings = &services.settings;
    let at_night = settings.get_bool("nightly.enabled") && settings.get_bool("nightly.files");
    push(
        "better",
        "Looking for better files",
        "All libraries",
        if at_night {
            format!(
                "At night, at most {} files a night, and {} questions to each indexer",
                settings.get_int("nightly.most_files"),
                settings.get_int("nightly.most_calls")
            )
        } else {
            "By day, a few files at a time. The search at night is off".into()
        },
        vec!["A file is replaced only by one that was checked. The old one is kept for 30 days.".into()],
    );
    for library in services.catalog.libraries()?.into_iter().filter(|l| l.kind != "music") {
        if library.preferences.iter().chain(&library.required).any(|entry| ar_catalog::asks_for_dub(entry)) {
            push(
                "dub",
                "The dub",
                &library.name,
                "Files without the dub are looked for with it".into(),
                if at_night { vec![] } else { vec!["Only at night, and that is off.".into()] },
            );
        }
        if let Some(convert) = &library.convert {
            let mut what = Vec::new();
            if convert.video != "keep" {
                what.push(convert.video.to_uppercase().replace('H', "H."));
            }
            if convert.max_height > 0 {
                what.push(format!("at most {} lines", convert.max_height));
            }
            if convert.audio != "keep" {
                what.push(format!("sound in {}", convert.audio.to_uppercase()));
            }
            what.push(format!("as {}", convert.container));
            push("convert", "Conversion", &library.name, what.join(", "), vec![if scope.everything {
                "The original is not kept, but for files that came with a takeover."
            } else {
                "The original of each of these files is kept until the takeover is done, and 30 days more. Until then both take room."
            }
            .into()]);
        }
    }
    let on = services.rules.rules()?.iter().filter(|rule| rule.enabled).count();
    if on > 0 {
        push(
            "file-rules",
            "Rules for files",
            "All libraries",
            format!("{} on", counted(on, "rule")),
            vec!["They look at files that come by a download. Those that are there already are only counted, until somebody starts a rule for them.".into()],
        );
    }
    Ok(out)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn nobody_else_can_read_the_copies_of_the_database() {
        let db = Db::open_temp().unwrap();
        let data_dir = db.path().parent().unwrap();
        // The database itself is open to others, as on a server from before.
        std::fs::set_permissions(db.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
        let copy = Copy::of(&db, data_dir).unwrap();
        std::fs::set_permissions(&copy.0, std::fs::Permissions::from_mode(0o644)).unwrap();
        let second = copy.again(data_dir).unwrap();
        let rights = |copy: &Copy| std::fs::metadata(&copy.0).unwrap().permissions().mode() & 0o777;
        assert_eq!(rights(&second), 0o600);
        copy.remove();
        assert_eq!(rights(&Copy::of(&db, data_dir).unwrap()), 0o600);
    }
}
