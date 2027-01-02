//! The import: carries out the plan line by line. Each line is finished or not begun, so that an import that was
//! broken off goes on with the first open one; doing a line twice changes nothing.

use std::collections::{BTreeSet, HashMap};

use ar_catalog::{CatalogError, Found, LibraryOptions, TitleDetail};
use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{now, thousands};
use ar_lifecycle::ItemState;

use crate::titles::{Episode, Shape, TitleRef, code};
use crate::{
    Data, FileData, LibraryData, MarkData, Part, Takeover, TakeoverError, TakeoverResult, TitleData, counted, marks,
};

/// What became of a line: nothing to say, or why it could not be done.
type Outcome = Result<Option<String>, String>;

impl Takeover {
    pub(crate) async fn carry_out(&self, run_id: i64) -> TakeoverResult<()> {
        self.folders_are_there(run_id)?;
        let total: i64 = self.db.read()?.query_row(
            "SELECT count(*) FROM takeover_line WHERE run_id = ?1 AND plan = 'take'",
            [run_id],
            |r| r.get(0),
        )?;
        let mut titles: HashMap<i64, TitleDetail> = HashMap::new();
        loop {
            let next: Option<(i64, String, String, String)> = self
                .db
                .read()?
                .query_row(
                    "SELECT id, part, label, data FROM takeover_line
                      WHERE run_id = ?1 AND plan = 'take' AND result IS NULL ORDER BY id LIMIT 1",
                    [run_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((id, part, label, data)) = next else { break };
            let open: i64 = self.db.read()?.query_row(
                "SELECT count(*) FROM takeover_line WHERE run_id = ?1 AND plan = 'take' AND result IS NULL",
                [run_id],
                |r| r.get(0),
            )?;
            self.step(
                run_id,
                "importing",
                &format!("{} of {}: {label}", thousands(total - open + 1), thousands(total)),
            )?;
            let data: Data = serde_json::from_str(&data).unwrap_or(Data::None);
            let outcome = match (Part::parse(&part), data) {
                (_, Data::Library(library)) => self.carry_library(&library)?,
                (_, Data::Title(title)) => self.carry_title(&title).await?,
                (_, Data::File(file)) => self.carry_file(&file, &mut titles)?,
                (_, Data::Mark(mark)) => self.carry_marks(&mark, &mut titles)?,
                (_, Data::None | Data::Unseen(_)) => Err("the line cannot be read".into()),
            };
            let (result, note) = match outcome {
                Ok(note) => ("done", note),
                Err(why) => ("skipped", Some(why)),
            };
            self.db
                .write()
                .execute("UPDATE takeover_line SET result = ?2, note = ?3 WHERE id = ?1", params![id, result, note])?;
        }
        let (files, came): (i64, i64) = self.db.read()?.query_row(
            "SELECT coalesce(sum(part = 'file'), 0), count(*) FROM takeover_line WHERE run_id = ?1 AND result = 'done'",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        self.db.write().execute(
            "UPDATE takeover_run SET state = 'done', step = NULL, finished_at = ?2 WHERE id = ?1 AND state = 'importing'",
            params![run_id, now()],
        )?;
        if came > 0 {
            let user: Option<i64> =
                self.db.read()?.query_row("SELECT user_id FROM takeover_run WHERE id = ?1", [run_id], |r| r.get(0))?;
            let text = format!(
                "Imported {} with their watch marks from other apps. They are left alone",
                counted(files as usize, "file")
            );
            self.lifecycle.record("imported", None, None, user, &text)?;
        }
        Ok(())
    }

    /// A folder that is missing or empty is a disk that is not connected. Then nothing is begun.
    fn folders_are_there(&self, run_id: i64) -> TakeoverResult<()> {
        let folders: BTreeSet<String> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT json_extract(data, '$.file.folder') FROM takeover_line
                  WHERE run_id = ?1 AND part = 'file' AND plan = 'take' AND result IS NULL",
            )?;
            stmt.query_map([run_id], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        let root = self.catalog.libraries_root();
        for folder in folders {
            let there = std::fs::read_dir(root.join(&folder)).is_ok_and(|mut entries| entries.next().is_some());
            if !there {
                return Err(TakeoverError::Stopped(format!(
                    "The folder {folder} is not there, or it is empty. Is the disk connected? Nothing more was done."
                )));
            }
        }
        Ok(())
    }

    fn carry_library(&self, data: &LibraryData) -> TakeoverResult<Outcome> {
        let libraries = self.catalog.libraries()?;
        if let Some(library) = libraries.iter().find(|l| l.folder == data.folder) {
            return Ok(Ok(Some(format!("The library {} is here", library.name))));
        }
        // The quality of a library that is there. Nothing is fetched for what comes in anyway.
        let near = libraries.iter().find(|l| l.kind == data.kind).or(libraries.iter().find(|l| l.kind != "music"));
        let quality = match near {
            Some(library) => library.quality_profile_id,
            None => self.catalog.quality_profiles()?.first().map(|p| p.id).unwrap_or(1),
        };
        let options = LibraryOptions { folder: Some(data.folder.clone()), ..Default::default() };
        let library = match self.catalog.create_library_with(&data.name, &data.kind, "keep", quality, &options) {
            Ok(library) => library,
            Err(CatalogError::Invalid(why)) => return Ok(Err(why)),
            Err(error) => return Err(error.into()),
        };
        self.db.write().execute(
            "INSERT INTO hands_off_library (library_id, at, made) VALUES (?1, ?2, 1)
             ON CONFLICT (library_id) DO UPDATE SET made = 1",
            params![library.id, now()],
        )?;
        for (server, key) in &data.links {
            // So that what is watched there later keeps coming in.
            if let Err(error) = self.servers.link_library(*server, library.id, Some(key)) {
                tracing::warn!(library = %library.name, %error, "the library could not be tied to the one of the media server");
            }
        }
        Ok(Ok(None))
    }

    fn mark_library(&self, library_id: i64) -> TakeoverResult<()> {
        self.db.write().execute(
            "INSERT OR IGNORE INTO hands_off_library (library_id, at) VALUES (?1, ?2)",
            params![library_id, now()],
        )?;
        Ok(())
    }

    /// Put a title in the catalogue and leave it alone, or leave alone one that is here and that nobody asks for.
    async fn carry_title(&self, data: &TitleData) -> TakeoverResult<Outcome> {
        let Some(library) = self.catalog.libraries()?.into_iter().find(|l| l.folder == data.folder) else {
            return Ok(Err(format!("there is no library for the folder {}", data.folder)));
        };
        let id = match self.here(&data.title)? {
            Some(id) => id,
            None => {
                let Found::AtTmdb(tmdb) = data.title.found else {
                    return Ok(Err("the title is not here any more".into()));
                };
                let added = if data.title.series {
                    self.catalog.add_series(tmdb, library.id).await
                } else {
                    self.catalog.add_movie(tmdb, library.id).await
                };
                match added {
                    Ok(title) => title.id,
                    Err(error @ (CatalogError::NotConfigured(_) | CatalogError::Upstream(_))) => {
                        return Err(TakeoverError::Stopped(format!("{error}. The import can go on later.")));
                    }
                    Err(CatalogError::NotFound(_)) => return Ok(Err("TMDB does not know it any more".into())),
                    Err(CatalogError::Invalid(why)) => return Ok(Err(why)),
                    Err(error) => return Err(error.into()),
                }
            }
        };
        let shape = Shape::of(&self.db, &self.catalog.title(id)?)?;
        if shape.hands_off && !shape.free {
            return Ok(Ok(None));
        }
        if !shape.free {
            return Ok(Ok(Some("Somebody asked for it meanwhile, so only its files are left alone".into())));
        }
        let follows = matches!(data.title.found, Found::Here(_)) && shape.library_id != Some(library.id);
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        if follows {
            // It goes where its files are. Its place from before is remembered, for when this library is taken away.
            tx.execute(
                "INSERT INTO takeover_place (title_id, from_library, library_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT (title_id) DO UPDATE SET library_id = excluded.library_id",
                params![id, shape.library_id, library.id],
            )?;
            tx.execute("UPDATE title SET library_id = ?2 WHERE id = ?1", [id, library.id])?;
        }
        tx.execute("INSERT OR IGNORE INTO hands_off_title (title_id, at) VALUES (?1, ?2)", params![id, now()])?;
        tx.commit()?;
        Ok(Ok(None))
    }

    /// The title of a line in the catalogue.
    fn here(&self, title: &TitleRef) -> TakeoverResult<Option<i64>> {
        Ok(match title.found {
            Found::Here(id) => {
                self.db.read()?.query_row("SELECT id FROM title WHERE id = ?1", [id], |r| r.get(0)).optional()?
            }
            Found::AtTmdb(tmdb) => {
                let source = if title.series { "tmdb_tv" } else { "tmdb_movie" };
                self.catalog.title_id_for(source, &tmdb.to_string())?
            }
        })
    }

    fn detail<'t>(
        &self,
        title: &TitleRef,
        kept: &'t mut HashMap<i64, TitleDetail>,
    ) -> TakeoverResult<Option<&'t TitleDetail>> {
        let Some(id) = self.here(title)? else { return Ok(None) };
        if !kept.contains_key(&id) {
            // Lines of one title follow each other, so one is enough to keep.
            kept.clear();
            kept.insert(id, self.catalog.title(id)?);
        }
        Ok(kept.get(&id))
    }

    fn carry_file(&self, data: &FileData, kept: &mut HashMap<i64, TitleDetail>) -> TakeoverResult<Outcome> {
        let Some(library) = self.catalog.libraries()?.into_iter().find(|l| l.folder == data.folder) else {
            return Ok(Err(format!("there is no library for the folder {}", data.folder)));
        };
        let Some(title) = self.detail(&data.title, kept)? else {
            return Ok(Err("its title did not come in".into()));
        };
        if title.library_id != Some(library.id) {
            return Ok(Err(format!("{} is in another library now", title.name)));
        }
        let taken: Option<i64> = self
            .db
            .read()?
            .query_row(
                "SELECT i.title_id FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE f.library_id = ?1 AND f.path = ?2 AND f.deleted_at IS NULL",
                params![library.id, data.path],
                |r| r.get(0),
            )
            .optional()?;
        // Here already, by Find files or by this line before the server stopped. In the second case the other
        // episodes of the file still follow below.
        if taken.is_some_and(|other| other != title.id) {
            return Ok(Err("AlphaReign knows this file as one of another title".into()));
        }
        // From now on what Find files meets here is the old app's too.
        self.mark_library(library.id)?;
        let (mut done, mut why) = (0, None);
        for episode in &data.episodes {
            let Some(item) = item_of(title, *episode) else {
                why.get_or_insert(format!("TMDB has no {} of {} any more", code(*episode), title.name));
                continue;
            };
            let has_it: bool = self.db.read()?.query_row(
                "SELECT EXISTS (SELECT 1 FROM media_file WHERE item_id = ?1 AND library_id = ?2 AND path = ?3 AND deleted_at IS NULL)",
                params![item, library.id, data.path],
                |r| r.get(0),
            )?;
            let state = self.lifecycle.item_state(item)?;
            if has_it {
                // The server stopped between the file and its state.
                if state.can_become(ItemState::OnDisk) && !matches!(state, ItemState::Watched) {
                    self.lifecycle.transition(item, ItemState::OnDisk, None)?;
                }
                done += 1;
                continue;
            }
            if state == ItemState::Downloading {
                why.get_or_insert("AlphaReign is downloading it".into());
                continue;
            }
            match self.importer.take_where_it_is(library.id, item, &data.path, Some(data.added_at))? {
                Ok(()) => done += 1,
                Err(reason) => {
                    why.get_or_insert(reason);
                }
            }
        }
        Ok(match (done, why) {
            (0, why) => Err(why.unwrap_or_else(|| "it is no movie or episode".into())),
            (_, why) => Ok(why),
        })
    }

    fn carry_marks(&self, data: &MarkData, kept: &mut HashMap<i64, TitleDetail>) -> TakeoverResult<Outcome> {
        let there: bool =
            self.db
                .read()?
                .query_row("SELECT EXISTS (SELECT 1 FROM user WHERE id = ?1)", [data.user_id], |r| r.get(0))?;
        if !there {
            return Ok(Err("the person has no account any more".into()));
        }
        let Some(title) = self.detail(&data.title, kept)? else {
            return Ok(Err("its title did not come in".into()));
        };
        let (mut done, mut missing) = (0, 0);
        for mark in &data.marks {
            match item_of(title, mark.episode) {
                Some(item) => {
                    marks::write(&self.db, &self.lifecycle, data.user_id, item, mark)?;
                    done += 1;
                }
                None => missing += 1,
            }
        }
        let note = (missing > 0)
            .then(|| format!("{} marks are of episodes that TMDB does not have any more", thousands(missing)));
        Ok(if done == 0 { Err(note.unwrap_or_default()) } else { Ok(note) })
    }
}

fn item_of(title: &TitleDetail, episode: Episode) -> Option<i64> {
    let fits = |item: &&ar_catalog::Item| match episode {
        Some((season, number)) => item.season_number == Some(season) && item.episode_number == Some(number),
        None => item.kind == "movie",
    };
    title.items.iter().find(fits).map(|item| item.id)
}
