//! The preview: reads the apps and the folders and makes the plan. Nothing but the plan is written.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ar_catalog::{Catalog, CatalogError, Found, Library};
use ar_db::rusqlite::params;
use ar_db::{now, thousands};
use ar_import::Named;
use ar_mediaservers::{MediaServerError, ServerItem};
use ar_sources::{AppFile, AppKind, AppTitle, Ids};

use crate::disk::{Disk, MIN_EPISODE_BYTES, MIN_MOVIE_BYTES, Tie, folder_of, parts};
use crate::marks::{Mark, Resume, change};
use crate::titles::{Episode, Shape, TitleRef, Titles, code, label};
use crate::{
    Choice, Data, FileData, LibraryData, Line, MarkData, Part, Plan, Takeover, TakeoverError, TitleData, UnseenData,
    counted,
};

/// The group of the files that an app has and that are not in the media folder.
pub const NOT_ON_THE_DISK: &str = "Not found on the disk";

/// What an app says about a file.
struct Claim {
    title: TitleRef,
    /// As the app counts them. `None`: its name says which.
    episodes: Option<Vec<(i64, i64)>>,
    /// Sonarr counts episodes as releases do.
    as_releases: bool,
    added_at: Option<i64>,
    /// The library folder the file is in, inside the media folder.
    folder: Result<String, String>,
    /// 0: Sonarr or Radarr, 1: a media server, 2: its name.
    rank: u8,
}

/// A folder that becomes a library.
#[derive(Default)]
struct NewFolder {
    movie: bool,
    anime_titles: HashSet<TitleRef>,
    titles: HashSet<TitleRef>,
    /// Which library of a media server shows it, and how many of its files came from there.
    shown_by: BTreeMap<(i64, String), usize>,
}

struct ServerLibraryItems {
    server_id: i64,
    server: String,
    key: String,
    series: bool,
    folders: Vec<String>,
    items: Vec<ServerItem>,
    /// Each linked person's view of it: id, name, items.
    people: Vec<(i64, String, Vec<ServerItem>)>,
}

struct AppTitles {
    source: i64,
    label: String,
    titles: Vec<(AppTitle, Vec<AppFile>)>,
}

pub struct Planner<'a> {
    on: &'a Takeover,
    run_id: i64,
    titles: Titles<'a>,
    libraries: Vec<Library>,
    disk: Disk,
    claims: BTreeMap<usize, Claim>,
    /// Files that are not taken whatever their name says, with why.
    left_out: BTreeMap<usize, String>,
    new_folders: BTreeMap<String, NewFolder>,
    /// Where a root folder of an app is on the disk.
    roots: HashMap<String, String>,
    lines: Vec<Line>,
}

fn upstream(what: &str, error: CatalogError) -> TakeoverError {
    match error {
        CatalogError::NotConfigured(_) | CatalogError::Upstream(_) => {
            TakeoverError::Stopped(format!("{what} could not be looked up: {error}"))
        }
        other => other.into(),
    }
}

fn kind_of(series: bool) -> &'static str {
    if series { "series" } else { "movie" }
}

impl<'a> Planner<'a> {
    pub fn new(on: &'a Takeover, run_id: i64) -> Result<Self, TakeoverError> {
        Ok(Self {
            on,
            run_id,
            titles: Titles::new(&on.db, &on.catalog),
            libraries: on.catalog.libraries()?,
            disk: Disk::default(),
            claims: BTreeMap::new(),
            left_out: BTreeMap::new(),
            new_folders: BTreeMap::new(),
            roots: HashMap::new(),
            lines: Vec::new(),
        })
    }

    pub async fn plan(mut self, choice: &Choice) -> Result<Vec<Line>, TakeoverError> {
        let apps = self.read_apps(choice).await?;
        let servers = self.read_servers(choice).await?;
        self.step("Looking through the folders")?;
        let inside = ar_db::media::inside(&self.on.db)?;
        self.disk = Disk::read(&self.on.catalog.libraries_root(), inside.as_deref());
        if self.disk.files.is_empty() {
            return Err(TakeoverError::Stopped(format!(
                "There is no video in the media folder {}. Is the disk connected, and is it the folder the other apps use?",
                self.on.catalog.libraries_root().display()
            )));
        }
        let app_titles = self.claim_from_apps(&apps).await?;
        self.claim_from_servers(&servers).await?;
        self.join_new_folders();
        self.step("Looking up the files no app knows")?;
        self.claim_by_name().await?;
        self.step("Comparing with what is here")?;
        let taken = self.plan_files()?;
        self.plan_titles(&app_titles, &taken).await?;
        self.plan_libraries()?;
        self.step("Comparing the watch marks")?;
        self.plan_marks(&servers)?;
        let order = |part: Part| match part {
            Part::Library => 0,
            Part::Title => 1,
            Part::File => 2,
            Part::Mark => 3,
        };
        self.lines.sort_by(|a, b| {
            (order(a.part), &a.shown, a.label.to_lowercase()).cmp(&(order(b.part), &b.shown, b.label.to_lowercase()))
        });
        Ok(self.lines)
    }

    fn step(&self, what: &str) -> Result<(), TakeoverError> {
        self.on.step(self.run_id, "previewing", what)
    }

    fn line(&mut self, part: Part, plan: Plan, label: String, why: Option<String>, shown: String, data: Data) {
        self.lines.push(Line { part, plan, label, why, shown, data });
    }

    // ----- reading ----------------------------------------------------------

    async fn read_apps(&self, choice: &Choice) -> Result<Vec<AppTitles>, TakeoverError> {
        let mut read = Vec::new();
        for id in &choice.apps {
            let source = self.on.connections.get(*id)?;
            self.step(&format!("Reading {}", source.name))?;
            let titles = source
                .client()?
                .titles_and_files()
                .await
                .map_err(|e| TakeoverError::Stopped(format!("{} could not be read: {e}", source.name)))?;
            let kind = AppKind::parse(&source.kind).map(AppKind::label).unwrap_or("The app");
            read.push(AppTitles { source: *id, label: kind.to_string(), titles });
        }
        Ok(read)
    }

    async fn read_servers(&mut self, choice: &Choice) -> Result<Vec<ServerLibraryItems>, TakeoverError> {
        let names: HashMap<i64, String> = {
            let conn = self.on.db.read()?;
            let mut stmt = conn.prepare("SELECT id, username FROM user")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        let mut read = Vec::new();
        let mut everybody: BTreeSet<(i64, i64)> = BTreeSet::new();
        for id in &choice.servers {
            let server = self.on.servers.get(*id)?;
            let failed =
                |e: MediaServerError| TakeoverError::Stopped(format!("{} could not be read: {e}", server.name));
            self.step(&format!("Reading {}", server.name))?;
            let client = server.client()?;
            let info = client.info().await.map_err(failed)?;
            for library in info.libraries.iter().filter(|l| matches!(l.kind.as_str(), "movie" | "series")) {
                self.step(&format!("Reading {} in {}", library.name, server.name))?;
                let series = library.kind == "series";
                let items = client.items(&library.key, series, None).await.map_err(failed)?;
                let mut people = Vec::new();
                for account in &server.accounts {
                    let Some(name) = names.get(&account.user_id).cloned() else { continue };
                    let theirs = match &account.token {
                        // The owner of a Plex server: the same answer as above.
                        None if server.kind == "plex" => Ok(items.clone()),
                        None => client.items(&library.key, series, Some(&account.server_user_id)).await,
                        Some(token) => {
                            client.with_token(token).items(&library.key, series, Some(&account.server_user_id)).await
                        }
                    };
                    match theirs {
                        Ok(theirs) => {
                            everybody.insert((server.id, account.user_id));
                            people.push((account.user_id, name, theirs));
                        }
                        // A library that is not shared with this person, or a share that was taken back.
                        Err(MediaServerError::Refused(why)) if account.token.is_some() => {
                            let why = format!("{} does not show this library to {name}: {why}", server.name);
                            self.line(Part::Mark, Plan::Skip, library.name.clone(), Some(why), name, Data::None);
                        }
                        Err(error) => return Err(failed(error)),
                    }
                }
                read.push(ServerLibraryItems {
                    server_id: server.id,
                    server: server.name.clone(),
                    key: library.key.clone(),
                    series,
                    folders: library.folders.clone(),
                    items,
                    people,
                });
            }
        }
        self.on.db.write().execute(
            "UPDATE takeover_run SET people = ?2 WHERE id = ?1",
            params![self.run_id, serde_json::to_string(&everybody).unwrap_or_default()],
        )?;
        Ok(read)
    }

    // ----- which title a file is --------------------------------------------

    /// The library folder a file is in: of a library that is here, else the folder of the app that holds it.
    fn folder_for(&self, disk_path: &str, app_path: &str, roots: &[String], series: bool) -> Result<String, String> {
        if let Some(library) = self.library_around(disk_path) {
            return if Catalog::library_fits(kind_of(series), &library.kind) {
                Ok(library.folder.clone())
            } else {
                Err(format!(
                    "it is in the library {}, which is not for {}",
                    library.name,
                    if series { "series" } else { "movies" }
                ))
            };
        }
        let folder = roots
            .iter()
            .find_map(|root| folder_of(root, app_path, disk_path))
            .ok_or("it is in no library, and the app does not say which folder it belongs to")?;
        if folder.is_empty() {
            return Err("it lies straight in the media folder, which cannot be a library itself. Choose the folder above as the media folder".into());
        }
        ar_catalog::library_folder(&folder).map_err(|e| e.to_string())?;
        let inside = format!("{}/", folder.to_lowercase());
        if let Some(library) = self.libraries.iter().find(|l| l.folder.to_lowercase().starts_with(&inside)) {
            return Err(format!(
                "the library {} lies inside the folder {folder}, which can therefore not be one",
                library.name
            ));
        }
        Ok(folder)
    }

    fn library_around(&self, disk_path: &str) -> Option<&Library> {
        self.libraries
            .iter()
            .find(|l| disk_path.strip_prefix(l.folder.as_str()).is_some_and(|rest| rest.starts_with('/')))
    }

    fn library_of(&self, folder: &str) -> Option<&Library> {
        self.libraries.iter().find(|l| l.folder == folder)
    }

    /// Note a file as one of a title, unless an app that knows better did so before.
    fn claim(&mut self, at: usize, claim: Claim, shown_by: Option<(i64, String)>) {
        if let Ok(folder) = &claim.folder
            && self.library_of(folder).is_none()
        {
            let new = self.new_folders.entry(folder.clone()).or_default();
            new.titles.insert(claim.title);
            if let Some(key) = shown_by {
                *new.shown_by.entry(key).or_default() += 1;
            }
        }
        match self.claims.get_mut(&at) {
            Some(known) => {
                known.added_at = match (known.added_at, claim.added_at) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                if known.folder.is_err() {
                    known.folder = claim.folder;
                }
            }
            None => {
                self.claims.insert(at, claim);
            }
        }
    }

    /// The titles of Sonarr and Radarr, and which of their files are on the disk. Returns the titles that are known
    /// at TMDB, each with the folder the app keeps it in.
    async fn claim_from_apps(&mut self, apps: &[AppTitles]) -> Result<Vec<(TitleRef, AppTitle)>, TakeoverError> {
        let mut known = Vec::new();
        for app in apps {
            let many = app.titles.len();
            for (count, (title, files)) in app.titles.iter().enumerate() {
                if count % 20 == 0 {
                    self.step(&format!(
                        "Looking up the titles of {}: {} of {}",
                        app.label,
                        thousands(count as i64),
                        thousands(many as i64)
                    ))?;
                }
                let name = label(&title.name, title.year);
                let ids = Ids { series: title.series, tmdb: title.tmdb, tvdb: title.tvdb, imdb: title.imdb.clone() };
                let mut seen = Vec::new();
                let (mut unseen, mut example) = (0, None);
                for file in files {
                    match self.disk.tie(&file.path, file.size) {
                        Tie::One(at) => seen.push((at, file)),
                        Tie::Several(all) => self.several(&all, &file.path),
                        Tie::Nothing => {
                            unseen += 1;
                            example.get_or_insert(file.path.as_str());
                        }
                    }
                }
                let data = Data::Unseen(UnseenData {
                    source: Some(app.source),
                    files: unseen,
                    root: title.root_folder.clone(),
                });
                let found = if ids.known().is_empty() {
                    Err(format!("{} has no TMDB, TVDB or IMDb id for it", app.label))
                } else {
                    match self.titles.resolve(&ids).await.map_err(|e| upstream(&name, e))? {
                        None => Err("TMDB does not know its ids".to_string()),
                        Some(found) => self.titles.load(found).await.map_err(|e| upstream(&name, e))?.map(|()| found),
                    }
                };
                let found = match found {
                    Ok(found) => found,
                    Err(why) => {
                        for (at, _) in &seen {
                            self.left_out.entry(*at).or_insert_with(|| why.clone());
                        }
                        self.line(Part::Title, Plan::Skip, name, Some(why), app.label.clone(), data);
                        continue;
                    }
                };
                if unseen > 0 {
                    self.unseen(&name, unseen, &app.label, example, data);
                }
                if !seen.is_empty() || files.is_empty() {
                    known.push((found, title.clone()));
                }
                let roots: Vec<String> = title.root_folder.iter().cloned().collect();
                for (at, file) in seen {
                    let here = self.disk.files[at].path.clone();
                    let folder = self.folder_for(&here, &file.path, &roots, title.series);
                    if let (Ok(folder), Some(root)) = (&folder, roots.first()) {
                        self.roots.entry(root.clone()).or_insert_with(|| folder.clone());
                    }
                    let claim = Claim {
                        title: found,
                        episodes: title.series.then(|| file.episodes.clone()).filter(|all| !all.is_empty()),
                        as_releases: true,
                        added_at: file.added_at,
                        folder: folder.clone(),
                        rank: 0,
                    };
                    self.claim(at, claim, None);
                    if title.anime
                        && let Some(new) = folder.ok().and_then(|folder| self.new_folders.get_mut(&folder))
                    {
                        new.anime_titles.insert(found);
                    }
                }
            }
        }
        Ok(known)
    }

    fn several(&mut self, files: &[usize], theirs: &str) {
        for at in files {
            self.left_out.entry(*at).or_insert_with(|| {
                format!("{} files fit {theirs} equally well, so it is not certain which one is meant", files.len())
            });
        }
    }

    fn unseen(&mut self, title: &str, files: usize, app: &str, example: Option<&str>, data: Data) {
        // Once for each app. A media server only says it of what no app said it of.
        let of = |data: &Data| match data {
            Data::Unseen(data) => Some(data.source),
            _ => None,
        };
        let same = |known: Option<Option<i64>>| known.is_some() && (of(&data) == Some(None) || of(&data) == known);
        if self.lines.iter().any(|l| l.part == Part::File && l.label == title && same(of(&l.data))) {
            return;
        }
        let mut why = format!(
            "{app} has {files} {} of it that AlphaReign does not find in the media folder",
            if files == 1 { "file" } else { "files" }
        );
        if let Some(example) = example {
            why.push_str(&format!(", such as {example}"));
        }
        self.line(Part::File, Plan::Skip, title.to_string(), Some(why), NOT_ON_THE_DISK.into(), data);
    }

    async fn claim_from_servers(&mut self, servers: &[ServerLibraryItems]) -> Result<(), TakeoverError> {
        for library in servers {
            let many = library.items.len();
            let mut unseen: BTreeMap<String, (usize, String)> = BTreeMap::new();
            for (count, item) in library.items.iter().enumerate() {
                if count % 200 == 0 {
                    self.step(&format!(
                        "Looking up the titles of {}: {} of {}",
                        library.server,
                        thousands(count as i64),
                        thousands(many as i64)
                    ))?;
                }
                let name = label(&item.name, item.year);
                for (path, size) in &item.files {
                    let at = match self.disk.tie(path, *size) {
                        Tie::One(at) => at,
                        Tie::Several(all) => {
                            self.several(&all, path);
                            continue;
                        }
                        Tie::Nothing => {
                            unseen.entry(name.clone()).or_insert((0, path.to_string())).0 += 1;
                            continue;
                        }
                    };
                    let here = self.disk.files[at].path.clone();
                    let folder = self.folder_for(&here, path, &library.folders, library.series);
                    let shown_by = Some((library.server_id, library.key.clone()));
                    if let Some(known) = self.claims.get(&at) {
                        // Only the day it was added and the folder are still of use. Two episodes of one file come as
                        // two items.
                        let (title, rank) = (known.title, known.rank);
                        let more = Claim {
                            title,
                            episodes: None,
                            as_releases: false,
                            added_at: item.added_at,
                            folder,
                            rank: 1,
                        };
                        self.claim(at, more, shown_by);
                        if rank == 1
                            && let Some(claim) = self.claims.get_mut(&at)
                            && let (Some(all), Some(episode)) = (&mut claim.episodes, item.episode)
                            && !all.contains(&episode)
                        {
                            all.push(episode);
                        }
                        continue;
                    }
                    let ids = ids_of(item, library.series);
                    if ids.known().is_empty() || self.left_out.contains_key(&at) {
                        continue;
                    }
                    let Some(title) = self.titles.resolve(&ids).await.map_err(|e| upstream(&name, e))? else {
                        continue;
                    };
                    if let Err(why) = self.titles.load(title).await.map_err(|e| upstream(&name, e))? {
                        self.left_out.insert(at, why);
                        continue;
                    }
                    let claim = Claim {
                        title,
                        episodes: item.episode.map(|episode| vec![episode]),
                        as_releases: false,
                        added_at: item.added_at,
                        folder,
                        rank: 1,
                    };
                    self.claim(at, claim, shown_by);
                }
            }
            for (name, (files, example)) in unseen {
                let data = Data::Unseen(UnseenData { source: None, files, root: None });
                self.unseen(&name, files, &library.server, Some(&example), data);
            }
        }
        Ok(())
    }

    /// Two apps can give a folder and one inside it. A library inside another one is not possible, so the outer one
    /// stands for both.
    fn join_new_folders(&mut self) {
        let folders: Vec<String> = self.new_folders.keys().cloned().collect();
        let mut moved: HashMap<String, String> = HashMap::new();
        for folder in &folders {
            let outer = folders.iter().find(|other| folder.starts_with(&format!("{other}/")));
            if let Some(outer) = outer {
                moved.insert(folder.clone(), outer.clone());
            }
        }
        for (inner, outer) in &moved {
            if let Some(new) = self.new_folders.remove(inner)
                && let Some(into) = self.new_folders.get_mut(outer)
            {
                into.titles.extend(new.titles);
                into.anime_titles.extend(new.anime_titles);
                for (key, count) in new.shown_by {
                    *into.shown_by.entry(key).or_default() += count;
                }
            }
        }
        let outer = |folder: &mut String| {
            if let Some(into) = moved.get(folder) {
                *folder = into.clone();
            }
        };
        self.roots.values_mut().for_each(outer);
        for claim in self.claims.values_mut() {
            if let Ok(folder) = &mut claim.folder {
                outer(folder);
            }
        }
        // One kind for each: what most of its titles are. The others are listed.
        for (folder, new) in &mut self.new_folders {
            let films = new.titles.iter().filter(|title| !title.series).count();
            new.movie = films * 2 > new.titles.len();
            for claim in self.claims.values_mut() {
                if claim.folder.as_ref() == Ok(folder) && claim.title.series == new.movie {
                    claim.folder =
                        Err(format!("the folder {folder} holds movies and series, and a library is for one of them"));
                }
            }
        }
    }

    /// Files in the folders of the import that no app knows, by their names, as Find files does.
    async fn claim_by_name(&mut self) -> Result<(), TakeoverError> {
        let mut folders: BTreeSet<String> = self.claims.values().filter_map(|c| c.folder.clone().ok()).collect();
        folders.extend(self.new_folders.keys().cloned());
        // What a folder's other files are, when they are all of one title.
        let mut of_folder: HashMap<(String, String), HashSet<TitleRef>> = HashMap::new();
        for (at, claim) in &self.claims {
            if let Ok(folder) = &claim.folder
                && let Some(top) = top_folder(&self.disk.files[*at].path, folder)
            {
                of_folder.entry((folder.clone(), top)).or_default().insert(claim.title);
            }
        }
        let known = self.known_files()?;
        let mut names: HashMap<(String, String), Result<TitleRef, String>> = HashMap::new();
        for at in 0..self.disk.files.len() {
            if self.claims.contains_key(&at) || self.left_out.contains_key(&at) {
                continue;
            }
            let file = self.disk.files[at].clone();
            let Some(folder) = folders.iter().find(|f| file.path.starts_with(&format!("{f}/"))).cloned() else {
                continue;
            };
            let library = self.library_of(&folder);
            let (series, anime) = match (library, self.new_folders.get(&folder)) {
                (Some(library), _) => (library.kind != "movie", library.kind == "anime"),
                (None, Some(new)) => (!new.movie, is_anime(new)),
                (None, None) => continue,
            };
            let library_id = library.map(|l| l.id);
            if known.contains(&file.path) || file.size < if series { MIN_EPISODE_BYTES } else { MIN_MOVIE_BYTES } {
                continue;
            }
            let stem = stem_of(&file.path).to_string();
            if series && ar_import::episodes_named(&stem, anime).is_none() {
                self.left_out.insert(at, "no app knows it, and its name does not say which episode it is".into());
                continue;
            }
            let top = top_folder(&file.path, &folder);
            let of_others = top.as_ref().and_then(|top| of_folder.get(&(folder.clone(), top.clone())));
            let title = match of_others {
                Some(titles) if titles.len() == 1 => titles.iter().next().copied().ok_or_else(String::new),
                _ => {
                    let key = top.unwrap_or_else(|| if series { ar_import::series_named(&stem) } else { stem.clone() });
                    match names.get(&(folder.clone(), key.clone())) {
                        Some(found) => found.clone(),
                        None => {
                            self.step(&format!("Looking up {key}"))?;
                            let found = self.by_name(library_id, series, &key).await?;
                            names.insert((folder.clone(), key), found.clone());
                            found
                        }
                    }
                }
            };
            match title {
                Ok(title) => {
                    let claim = Claim {
                        title,
                        episodes: None,
                        as_releases: false,
                        added_at: None,
                        folder: Ok(folder),
                        rank: 2,
                    };
                    self.claims.insert(at, claim);
                }
                Err(why) => {
                    self.left_out.insert(at, format!("no app knows it, and {why}"));
                }
            }
        }
        Ok(())
    }

    async fn by_name(
        &mut self,
        library_id: Option<i64>,
        series: bool,
        key: &str,
    ) -> Result<Result<TitleRef, String>, TakeoverError> {
        let found = self.on.importer.find_by_name(library_id, series, key).await.map_err(|e| upstream(key, e))?;
        let title = match found {
            Ok(found) => self.titles.here_if_known(TitleRef { series, found })?,
            Err(why) => return Ok(Err(why)),
        };
        Ok(self.titles.load(title).await.map_err(|e| upstream(key, e))?.map(|()| title))
    }

    /// The files AlphaReign has, as paths in the media folder.
    fn known_files(&self) -> Result<HashSet<String>, TakeoverError> {
        let conn = self.on.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT l.folder || '/' || f.path FROM media_file f JOIN library l ON l.id = f.library_id
              WHERE f.deleted_at IS NULL",
        )?;
        Ok(stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    // ----- what happens with each -------------------------------------------

    /// One line for each file. Returns for each title the folder its files are taken into.
    fn plan_files(&mut self) -> Result<HashMap<TitleRef, String>, TakeoverError> {
        let known = self.known_files()?;
        // A title lives in one library. A new one goes where most of its files are, and so does one that is here as a
        // name only.
        let mut votes: HashMap<TitleRef, BTreeMap<String, usize>> = HashMap::new();
        for claim in self.claims.values() {
            if let Ok(folder) = &claim.folder {
                *votes.entry(claim.title).or_default().entry(folder.clone()).or_default() += 1;
            }
        }
        let home: HashMap<TitleRef, String> = votes
            .into_iter()
            .filter_map(|(title, folders)| {
                // Of two that have as many, the one it is in.
                let own = self.titles.get(&title).and_then(|shape| self.folder_of_shape(shape));
                let most = folders.into_iter().max_by(|a, b| {
                    let is_own = |folder: &String| own == Some(folder.as_str());
                    a.1.cmp(&b.1).then(is_own(&a.0).cmp(&is_own(&b.0))).then(b.0.cmp(&a.0))
                })?;
                Some((title, most.0))
            })
            .collect();
        // What the apps know goes before what a name says, and of two files the larger one comes first.
        let mut order: Vec<usize> = self.claims.keys().copied().collect();
        order.sort_by_key(|at| (self.claims[at].rank, std::cmp::Reverse(self.disk.files[*at].size)));
        let root = self.on.catalog.libraries_root();
        let mut taken: HashMap<TitleRef, String> = HashMap::new();
        for at in order {
            let file = self.disk.files[at].clone();
            let claim = &self.claims[&at];
            let (title, added_at) = (claim.title, claim.added_at);
            let data = |folder: &str, episodes: Vec<Episode>| {
                Data::File(FileData {
                    title,
                    folder: folder.to_string(),
                    path: inside(&file.path, folder),
                    size: file.size,
                    added_at: added_at.unwrap_or_else(|| ar_import::file_date(&root.join(&file.path))),
                    episodes,
                })
            };
            if known.contains(&file.path) {
                let folder = self.library_around(&file.path).map(|l| l.folder.clone()).unwrap_or_default();
                let data = data(&folder, vec![]);
                self.line(Part::File, Plan::Here, file.path, None, self.library_name(&folder), data);
                continue;
            }
            let folder = match &claim.folder {
                Ok(folder) => folder.clone(),
                Err(why) => {
                    let (why, data) = (why.clone(), data("", vec![]));
                    self.line(Part::File, Plan::Skip, file.path, Some(why), String::new(), data);
                    continue;
                }
            };
            let shown = self.library_name(&folder);
            let outcome = self.slots_for(at, &file.path, &folder, home.get(&title));
            let label = self.titles.get(&title).map(|s| s.label.clone()).unwrap_or_default();
            match outcome {
                Ok(slots) => {
                    let episodes = slots
                        .iter()
                        .filter_map(|slot| {
                            let slot = self.titles.get_mut(&title)?.slots.get_mut(*slot)?;
                            slot.gets = Some(file.path.clone());
                            Some(slot.episode)
                        })
                        .collect::<Vec<_>>();
                    let codes: Vec<String> = episodes.iter().map(|e| code(*e)).filter(|c| !c.is_empty()).collect();
                    let as_title = [vec![label], codes].concat().join(" ");
                    let why = if self.claims[&at].rank == 2 { format!("By its name: {as_title}") } else { as_title };
                    taken.entry(title).or_insert_with(|| folder.clone());
                    let data = data(&folder, episodes);
                    self.line(Part::File, Plan::Take, file.path, Some(why), shown, data);
                }
                Err(why) => {
                    let data = data(&folder, vec![]);
                    self.line(Part::File, Plan::Skip, file.path, Some(why), shown, data);
                }
            }
        }
        for (at, why) in std::mem::take(&mut self.left_out) {
            if self.claims.contains_key(&at) {
                continue;
            }
            let file = self.disk.files[at].clone();
            if known.contains(&file.path) {
                continue;
            }
            let shown = self.library_around(&file.path).map(|l| l.name.clone()).unwrap_or_default();
            self.line(Part::File, Plan::Skip, file.path, Some(why), shown, Data::None);
        }
        Ok(taken)
    }

    /// The folder of the library a title is in.
    fn folder_of_shape(&self, shape: &Shape) -> Option<&str> {
        let id = shape.library_id?;
        self.libraries.iter().find(|library| library.id == id).map(|library| library.folder.as_str())
    }

    fn library_name(&self, folder: &str) -> String {
        match self.library_of(folder) {
            Some(library) => library.name.clone(),
            None => parts(folder).last().unwrap_or(&"").to_string(),
        }
    }

    /// Which film or episodes a file is for, or why it is not taken.
    fn slots_for(&self, at: usize, path: &str, folder: &str, home: Option<&String>) -> Result<Vec<usize>, String> {
        let claim = &self.claims[&at];
        let shape = self.titles.get(&claim.title).ok_or("the title could not be read")?;
        let bound = shape.library_id.filter(|_| !shape.free);
        match bound.map(|id| self.libraries.iter().find(|l| l.id == id)) {
            Some(Some(library)) if library.folder != folder => {
                return Err(format!("{} is in the library {}, and this file is not", shape.label, library.name));
            }
            None if home.is_some_and(|home| home != folder) => {
                return Err(format!(
                    "most files of {} are in another folder, and a title is in one library",
                    shape.label
                ));
            }
            _ => {}
        }
        let (wanted, missing): (Vec<Option<usize>>, Vec<String>) = if !claim.title.series {
            (vec![shape.slot(None, false)], vec![String::new()])
        } else {
            let of = |episodes: &[(i64, i64)]| {
                episodes.iter().map(|e| (shape.slot(Some(*e), claim.as_releases), code(Some(*e)))).unzip()
            };
            match &claim.episodes {
                Some(episodes) => of(episodes),
                None => {
                    let anime = match (self.library_of(folder), self.new_folders.get(folder)) {
                        (Some(library), _) => library.kind == "anime",
                        (None, new) => new.is_some_and(is_anime),
                    };
                    match ar_import::episodes_named(stem_of(path), anime) {
                        None => return Err("its name does not say which episode it is".into()),
                        Some(Named::InSeason(season, numbers)) => {
                            of(&numbers.iter().map(|number| (season, *number)).collect::<Vec<_>>())
                        }
                        Some(Named::FromFirst(numbers)) => {
                            numbers.iter().map(|n| (shape.slot_from_first(*n), format!("episode {n}"))).unzip()
                        }
                    }
                }
            }
        };
        let mut slots = Vec::new();
        let mut miss = None;
        for (slot, name) in wanted.into_iter().zip(missing) {
            let Some(at) = slot else {
                miss.get_or_insert(format!("TMDB has no {name} of {}", shape.label));
                continue;
            };
            match self.why_not(shape, at) {
                None => slots.push(at),
                Some(why) => {
                    miss.get_or_insert(why);
                }
            }
        }
        slots.dedup();
        match (slots.is_empty(), miss) {
            (true, Some(why)) => Err(why),
            (true, None) => Err("it is no movie or episode of it".into()),
            _ => Ok(slots),
        }
    }

    /// Why a film or episode gets no file.
    fn why_not(&self, shape: &Shape, at: usize) -> Option<String> {
        let slot = &shape.slots[at];
        let name = format!("{} {}", shape.label, code(slot.episode)).trim().to_string();
        if let Some(other) = &slot.gets {
            return Some(format!("{name} gets another file: {other}"));
        }
        if !slot.files.is_empty() {
            let root = self.on.catalog.libraries_root();
            let there = slot.files.iter().find(|(library, path)| {
                let folder = self.libraries.iter().find(|l| l.id == *library).map(|l| l.folder.as_str()).unwrap_or("");
                root.join(folder).join(path).exists()
            });
            if let Some((_, path)) = there {
                return Some(format!("{name} has a file already, which it keeps: {path}"));
            }
            if !slot.hands_off {
                return Some(format!("the file AlphaReign had for {name} is gone, and AlphaReign looks after it"));
            }
            return None;
        }
        (slot.state == "downloading").then(|| format!("AlphaReign is downloading {name}"))
    }

    /// One line for each title that comes in, that is left alone from now on, or that was here.
    async fn plan_titles(
        &mut self,
        from_apps: &[(TitleRef, AppTitle)],
        taken: &HashMap<TitleRef, String>,
    ) -> Result<(), TakeoverError> {
        let mut done: HashSet<TitleRef> = HashSet::new();
        let mut all: Vec<(TitleRef, Option<&AppTitle>)> = from_apps.iter().map(|(t, app)| (*t, Some(app))).collect();
        all.extend(self.claims.values().map(|claim| (claim.title, None)));
        for (title, app) in all {
            if !done.insert(title) {
                continue;
            }
            let Some(shape) = self.titles.get(&title) else { continue };
            let label = shape.label.clone();
            let gets_files = taken.get(&title);
            if let Found::Here(_) = title.found {
                let own = self.folder_of_shape(shape).unwrap_or_default().to_string();
                let (plan, why, folder) = match gets_files.filter(|_| shape.free) {
                    Some(folder) if *folder != own => {
                        let from = match own.is_empty() {
                            true => "in no library".to_string(),
                            false => format!("in the library {}", self.library_name(&own)),
                        };
                        let why = format!(
                            "It is here without a file, {from}. It goes to the library of its files, and is left alone from now on"
                        );
                        (Plan::Take, Some(why), folder.clone())
                    }
                    Some(_) if shape.idle() => {
                        (Plan::Take, Some("It is here without a file. It is left alone from now on".to_string()), own)
                    }
                    _ => (Plan::Here, None, own),
                };
                let shown = self.library_name(&folder);
                self.line(Part::Title, plan, label, why, shown, Data::Title(TitleData { title, folder }));
                continue;
            }
            let folder = match (gets_files, app) {
                (Some(folder), _) => Ok(folder.clone()),
                (None, Some(app)) => self.folder_of_title(app),
                // Only its files brought it up, and none of them is taken.
                (None, None) => continue,
            };
            match folder {
                Ok(folder) => {
                    let why = gets_files.is_none().then(|| "It has no file. Nothing is fetched for it".to_string());
                    let shown = self.library_name(&folder);
                    self.line(Part::Title, Plan::Take, label, why, shown, Data::Title(TitleData { title, folder }));
                }
                Err(why) => self.line(Part::Title, Plan::Skip, label, Some(why), String::new(), Data::None),
            }
        }
        Ok(())
    }

    /// The library folder of a title without a file: the one the app's other titles are in, else one of that name,
    /// else the default of its kind.
    fn folder_of_title(&self, app: &AppTitle) -> Result<String, String> {
        let fits = |folder: &String| match (self.library_of(folder), self.new_folders.get(folder)) {
            (Some(library), _) => Catalog::library_fits(kind_of(app.series), &library.kind),
            (None, Some(new)) => new.movie != app.series,
            (None, None) => false,
        };
        if let Some(folder) = app.root_folder.as_ref().and_then(|root| self.roots.get(root)).filter(|f| fits(f)) {
            return Ok(folder.clone());
        }
        let of_kind = || self.libraries.iter().filter(|l| Catalog::library_fits(kind_of(app.series), &l.kind));
        let name = app.root_folder.as_deref().and_then(|root| parts(root).last().map(|name| name.to_lowercase()));
        of_kind()
            .find(|l| {
                name.as_deref().is_some_and(|name| parts(&l.folder).last().is_some_and(|f| f.to_lowercase() == name))
            })
            .or_else(|| of_kind().find(|l| (l.kind == "anime") == app.anime && l.is_default))
            .or_else(|| of_kind().find(|l| l.is_default))
            .or_else(|| of_kind().next())
            .map(|l| l.folder.clone())
            .or_else(|| self.new_folders.iter().find(|(_, new)| new.movie != app.series).map(|(f, _)| f.clone()))
            .ok_or_else(|| format!("there is no library for {}", if app.series { "series" } else { "movies" }))
    }

    /// The libraries that come new, and those that get files.
    fn plan_libraries(&mut self) -> Result<(), TakeoverError> {
        let used: BTreeSet<String> = self
            .lines
            .iter()
            .filter(|line| line.plan == Plan::Take)
            .filter_map(|line| match &line.data {
                Data::Title(title) => Some(title.folder.clone()),
                Data::File(file) => Some(file.folder.clone()),
                _ => None,
            })
            .collect();
        let mut names: HashSet<String> = self.libraries.iter().map(|l| l.name.to_lowercase()).collect();
        for folder in used {
            if let Some(library) = self.library_of(&folder) {
                let data =
                    LibraryData { folder, kind: library.kind.clone(), name: library.name.clone(), links: vec![] };
                self.line(Part::Library, Plan::Here, library.name.clone(), None, String::new(), Data::Library(data));
                continue;
            }
            let Some(new) = self.new_folders.get(&folder) else { continue };
            let kind = if new.movie {
                "movie"
            } else if is_anime(new) {
                "anime"
            } else {
                "series"
            };
            // A server shows a library of its own; of two that show the same folder, the one with most of it.
            let mut links: BTreeMap<i64, (usize, String)> = BTreeMap::new();
            for ((server, key), count) in &new.shown_by {
                let best = links.entry(*server).or_default();
                if *count > best.0 {
                    *best = (*count, key.clone());
                }
            }
            let links = links.into_iter().map(|(server, (_, key))| (server, key)).collect();
            let own: String = parts(&folder).last().unwrap_or(&"Library").chars().take(60).collect();
            let name = (1..)
                .map(|n| if n == 1 { own.clone() } else { format!("{own} {n}") })
                .find(|name| !names.contains(&name.to_lowercase()))
                .unwrap_or(own);
            names.insert(name.to_lowercase());
            let why = format!("New, for the folder {folder}");
            let data = LibraryData { folder, kind: kind.into(), name: name.clone(), links };
            self.line(Part::Library, Plan::Take, name, Some(why), String::new(), Data::Library(data));
        }
        Ok(())
    }

    // ----- watch marks ------------------------------------------------------

    fn plan_marks(&mut self, servers: &[ServerLibraryItems]) -> Result<(), TakeoverError> {
        let coming: HashSet<TitleRef> = self
            .lines
            .iter()
            .filter(|line| line.plan == Plan::Take)
            .filter_map(|line| match &line.data {
                Data::Title(data) => Some(data.title),
                _ => None,
            })
            .collect();
        let mut names: HashMap<i64, String> = HashMap::new();
        let mut marks: BTreeMap<(i64, String), (TitleRef, BTreeMap<Episode, Mark>)> = BTreeMap::new();
        let mut missed: BTreeMap<(i64, String, String), usize> = BTreeMap::new();
        for library in servers {
            for (user_id, name, items) in &library.people {
                names.insert(*user_id, name.clone());
                for item in items.iter().filter(|item| item.played || item.resume.is_some()) {
                    let Some(mark) = mark_of(item) else { continue };
                    let named = label(&item.name, item.year);
                    let mut miss =
                        |why: &str| *missed.entry((*user_id, named.clone(), why.to_string())).or_default() += 1;
                    let (title, slot) = match self.slot_of_item(item, library.series)? {
                        Some((title, Some(slot))) => (title, slot),
                        Some((title, None)) => {
                            let known = self.titles.get(&title).map(|s| s.label.clone()).unwrap_or_default();
                            miss(&format!("TMDB has no such episode of {known}"));
                            continue;
                        }
                        None => {
                            miss("the title does not come in");
                            continue;
                        }
                    };
                    if !matches!(title.found, Found::Here(_)) && !coming.contains(&title) {
                        miss("the title does not come in");
                        continue;
                    }
                    let Some(shape) = self.titles.get(&title) else { continue };
                    let (episode, label) = (shape.slots[slot].episode, shape.label.clone());
                    let mark = Mark { episode, ..mark };
                    let all = &mut marks.entry((*user_id, label)).or_insert_with(|| (title, BTreeMap::new())).1;
                    match all.get_mut(&episode) {
                        Some(known) => known.join(mark),
                        None => {
                            all.insert(episode, mark);
                        }
                    }
                }
            }
        }
        for ((user_id, label), (title, all)) in marks {
            let shown = names.get(&user_id).cloned().unwrap_or_default();
            let total = all.len();
            let mut new = Vec::new();
            {
                let conn = self.on.db.read()?;
                let shape = self.titles.get(&title);
                for (episode, mark) in all {
                    let item = shape.and_then(|s| s.slots.iter().find(|slot| slot.episode == episode)?.item);
                    let is_new = match item {
                        Some(item) => change(&conn, user_id, item, &mark)?.is_something(),
                        None => true,
                    };
                    if is_new {
                        new.push(mark);
                    }
                }
            }
            if new.is_empty() {
                let why = Some(summary(total, 0));
                self.line(Part::Mark, Plan::Here, label, why, shown, Data::None);
                continue;
            }
            let watched = new.iter().filter(|mark| mark.played_at.is_some()).count();
            let resumes = new.iter().filter(|mark| mark.resume.is_some()).count();
            let data = Data::Mark(MarkData { user_id, title, marks: new });
            self.line(Part::Mark, Plan::Take, label, Some(summary(watched, resumes)), shown, data);
        }
        for ((user_id, label, why), count) in missed {
            let shown = names.get(&user_id).cloned().unwrap_or_default();
            let why = format!("{}: {why}", counted(count, "mark"));
            self.line(Part::Mark, Plan::Skip, label, Some(why), shown, Data::None);
        }
        Ok(())
    }

    /// The film or episode an item of a media server is: by its file where that is known, else by its ids.
    fn slot_of_item(
        &mut self,
        item: &ServerItem,
        series: bool,
    ) -> Result<Option<(TitleRef, Option<usize>)>, TakeoverError> {
        for (path, size) in &item.files {
            let Tie::One(at) = self.disk.tie(path, *size) else { continue };
            let Some(claim) = self.claims.get(&at).filter(|claim| claim.title.series == series) else { continue };
            let Some(shape) = self.titles.get(&claim.title) else { continue };
            let slot = match &claim.episodes {
                Some(episodes) if episodes.len() == 1 => shape.slot(Some(episodes[0]), claim.as_releases),
                _ => shape.slot(item.episode, false),
            };
            return Ok(Some((claim.title, slot)));
        }
        let Some(title) = self.titles.look_up(&ids_of(item, series))? else { return Ok(None) };
        if self.titles.get(&title).is_none() {
            let Found::Here(id) = title.found else { return Ok(None) };
            let shape = crate::titles::Shape::of(&self.on.db, &self.on.catalog.title(id)?)?;
            self.titles.keep(title, shape);
        }
        Ok(self.titles.get(&title).map(|shape| (title, shape.slot(item.episode, false))))
    }
}

fn is_anime(new: &NewFolder) -> bool {
    !new.movie && new.anime_titles.len() * 2 > new.titles.len()
}

fn ids_of(item: &ServerItem, series: bool) -> Ids {
    let number = |id: &Option<String>| id.as_deref().and_then(|id| id.parse::<i64>().ok()).filter(|id| *id > 0);
    Ids { series, tmdb: number(&item.tmdb), tvdb: number(&item.tvdb), imdb: item.imdb.clone() }
}

fn mark_of(item: &ServerItem) -> Option<Mark> {
    let dated = item.played_at.is_some();
    let at = item.played_at.or(item.added_at).unwrap_or_else(now);
    let resume = item.resume.map(|position| Resume { position, duration: item.duration, at });
    // Seen, and begun again: the server has one day for both. The viewing is a second older, so that it goes on.
    let played_at = item.played.then_some(if resume.is_some() { at - 1 } else { at });
    (played_at.is_some() || resume.is_some()).then_some(Mark {
        episode: None,
        played_at,
        dated,
        plays: item.plays,
        resume,
    })
}

fn summary(watched: usize, resumes: usize) -> String {
    match (watched, resumes) {
        (watched, 0) => format!("{watched} watched"),
        (0, resumes) => format!("{resumes} begun"),
        (watched, resumes) => format!("{watched} watched, {resumes} begun"),
    }
}

/// The first folder below a library folder, which names the title.
fn top_folder(path: &str, folder: &str) -> Option<String> {
    let inside = inside(path, folder);
    inside.split_once('/').map(|(top, _)| top.to_string())
}

fn inside(path: &str, folder: &str) -> String {
    path.strip_prefix(folder).map(|rest| rest.trim_start_matches('/')).unwrap_or(path).to_string()
}

fn stem_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}
