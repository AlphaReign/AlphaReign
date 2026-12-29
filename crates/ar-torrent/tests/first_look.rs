//! A season pack for a file rule is judged by its first episode: the rest is fetched only when that one is right.

mod seeder;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_torrent::{FirstLook, Look, Outcome, Torrents};
use seeder::Seeder;
use serde_json::json;

const EPISODE: usize = 16 * 1024 * 1024;
const EPISODES: usize = 5;

/// An invented pack: each episode is filled with its own number.
fn pack(data: &std::path::Path) -> PathBuf {
    let folder = data.join("Made.Up.Show.S01.1080p.BluRay.H.264-PACK");
    std::fs::create_dir_all(&folder).unwrap();
    for n in 1..=EPISODES {
        std::fs::write(folder.join(format!("Made.Up.Show.S01E0{n}.mkv")), vec![n as u8; EPISODE]).unwrap();
    }
    folder
}

struct World {
    db: Db,
    torrents: Torrents,
    seeder: Seeder,
    /// What is said of each episode that is looked at, and which were.
    says: Arc<Mutex<Vec<Look>>>,
    looked: Arc<Mutex<Vec<String>>>,
}

impl World {
    async fn new() -> World {
        let db = Db::open_temp().unwrap();
        let data = db.path().parent().unwrap().to_path_buf();
        let settings = Settings::load(db.clone()).unwrap();
        let port = 47_000 + (std::process::id() % 1000) as i64;
        settings.set("torrents.listen_port", json!(port)).unwrap();
        settings.set("torrents.upnp", json!(false)).unwrap();
        settings.set("torrents.trackers", json!("")).unwrap();
        settings.set("storage.min_free_gb", json!(0)).unwrap();
        let seeder = Seeder::new(&pack(&data)).await;
        db.write()
            .execute_batch(
                "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'series', 'Made Up Show', 'm', 1);
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, state, state_changed_at)
                   VALUES (1, 1, 'episode', 1, 2, 'downloading', 1);",
            )
            .unwrap();
        let torrents = Torrents::new(db.clone(), settings, &data).with_downloads_root(data.join("downloads/torrents"));
        let (says, looked) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (answers, seen) = (says.clone(), looked.clone());
        torrents.look_first(FirstLook {
            // The second, fourth and fifth episode are wanted.
            choose: Box::new(|_, videos| {
                let place =
                    |n| videos.iter().position(|(name, _)| name.ends_with(format!("Made.Up.Show.S01E0{n}.mkv")));
                Some([2, 4, 5].into_iter().filter_map(place).collect())
            }),
            judge: Box::new(move |_, folder, videos, place| {
                let name = videos[place].0.file_name().unwrap().to_string_lossy().into_owned();
                let whole = std::fs::read(folder.join(&videos[place].0)).unwrap();
                let number = name.as_bytes()[name.len() - 5] - b'0';
                assert!(whole.len() == EPISODE && whole.iter().all(|byte| *byte == number), "{name} is all there");
                seen.lock().unwrap().push(name);
                let look = answers.lock().unwrap().remove(0);
                Box::pin(async move { look })
            }),
        });
        World { db, torrents, seeder, says, looked }
    }

    fn queue(&self) -> i64 {
        let conn = self.db.write();
        conn.execute(
            "INSERT INTO release (item_id, protocol, title, guid, download_url, torrent, found_at)
             VALUES (1, 'torrent', 'Made.Up.Show.S01', 'g' || random(), 'http://indexer.test/x', ?1, ?2)",
            params![self.seeder.torrent, now()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO download (item_id, release_id, protocol, name, state, for_rule, created_at)
             VALUES (1, ?1, 'torrent', 'Made.Up.Show.S01', 'queued', 2, ?2)",
            params![conn.last_insert_rowid(), now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// What becomes of the pack when this is said of its episodes, and how many episodes were fetched for it.
    async fn run(&self, id: i64, says: &[Look]) -> (Outcome, f64) {
        *self.says.lock().unwrap() = says.to_vec();
        self.looked.lock().unwrap().clear();
        let before = self.seeder.given();
        let run = tokio::time::timeout(std::time::Duration::from_secs(90), self.torrents.run(id));
        let outcome = run.await.expect("it comes to an end").unwrap();
        assert!(self.says.lock().unwrap().is_empty(), "each answer was asked for");
        (outcome, (self.seeder.given() - before) as f64 / EPISODE as f64)
    }

    fn state(&self, id: i64) -> String {
        let conn = self.db.read().unwrap();
        conn.query_row("SELECT state FROM download WHERE id = ?1", [id], |r| r.get(0)).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rest_of_a_pack_is_fetched_only_when_its_first_episode_is_right() {
    let w = World::new().await;
    let looked = || w.looked.lock().unwrap().clone();
    let (second, fourth) = ("Made.Up.Show.S01E02.mkv".to_string(), "Made.Up.Show.S01E04.mkv".to_string());
    let doubt = |offer| Look::Doubt { why: "It is shorter.".into(), offer };

    // Not wanted: one episode was fetched, and nothing stays of it.
    let id = w.queue();
    let (outcome, fetched) = w.run(id, &[Look::Refuse("The wrong language.".into())]).await;
    let Outcome::Stopped { reason, offer: false } = outcome else { panic!("{outcome:?}") };
    assert_eq!(
        (reason.as_str(), looked(), w.state(id).as_str()),
        ("The wrong language.", vec![second.clone()], "failed")
    );
    assert!((0.9..1.5).contains(&fetched), "{fetched} episodes");
    assert!(!w.torrents.folder_of(id).unwrap().unwrap().exists());

    // In doubt about one, a second one is asked for: when that is right, all of it comes.
    let id = w.queue();
    let (outcome, fetched) = w.run(id, &[doubt(true), Look::Fetch]).await;
    let Outcome::Ready { folder } = outcome else { panic!("{outcome:?}") };
    assert_eq!(looked(), [second.clone(), fourth.clone()]);
    assert!(fetched >= 4.9, "{fetched} episodes");
    for n in 1..=EPISODES {
        let name = format!("Made.Up.Show.S01E0{n}.mkv");
        assert!(std::fs::read(folder.join(&name)).unwrap() == vec![n as u8; EPISODE], "{name}");
    }
    w.torrents.remove(id).await;

    // Both are not right, and by so little that a person may want it: what is there stays, and it goes on from there.
    let id = w.queue();
    let (outcome, fetched) = w.run(id, &[doubt(true), doubt(false)]).await;
    assert!(matches!(outcome, Outcome::Stopped { offer: true, .. }), "{outcome:?}");
    assert!((1.9..2.8).contains(&fetched), "{fetched} episodes");
    let folder = w.torrents.folder_of(id).unwrap().unwrap();
    assert!(folder.is_dir());
    w.db.write().execute("UPDATE download SET state = 'queued' WHERE id = ?1", [id]).unwrap();
    let (outcome, fetched) = w.run(id, &[Look::Fetch]).await;
    assert!(matches!(outcome, Outcome::Ready { .. }), "{outcome:?}");
    assert!((2.0..3.2).contains(&fetched), "only what was missing: {fetched} episodes");
    w.torrents.remove(id).await;
    assert!(!folder.exists());
}
