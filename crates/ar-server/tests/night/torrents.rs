//! Torrents nobody seeds, and posts that are not whole (docs/nightly-search.md, *What failed is not taken again at once*), with
//! invented indexers.

use ar_indexers::Blame;

use super::night::single;
use super::*;

/// What an invented torrent site has: name, the digit its info hash is made of, and the seeders it says.
type Site = Arc<Mutex<Vec<(String, Option<char>, Option<i64>)>>>;

async fn answer(State((site, name)): State<(Site, String)>) -> String {
    let items: String = site
        .lock()
        .unwrap()
        .iter()
        .map(|(title, hash, seeders)| {
            let guid = format!("{name}-{title}");
            let link = match hash {
                Some(digit) => format!("magnet:?xt=urn:btih:{}", String::from(*digit).repeat(40)),
                None => format!("http://{name}.test/{title}.torrent"),
            };
            let seeders =
                seeders.map(|n| format!("<torznab:attr name=\"seeders\" value=\"{n}\"/>")).unwrap_or_default();
            format!(
                "<item><title>{title}</title><guid>{guid}</guid><link>{link}</link>\
                 <pubDate>Wed, 21 Jan 2026 10:00:00 +0000</pubDate>\
                 <torznab:attr name=\"size\" value=\"9000000000\"/>{seeders}</item>"
            )
        })
        .collect();
    format!("<rss xmlns:torznab=\"x\"><channel>{items}</channel></rss>")
}

impl World {
    /// One more indexer, of torrents.
    async fn torrent_site(&self, name: &str) -> Site {
        let site = Site::default();
        let app = Router::new().route("/api", get(answer)).with_state((site.clone(), name.to_lowercase()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        self.state.indexers.create("torznab", name, &url, "key").unwrap();
        site
    }

    fn fails_as(&self, why: &str, blame: Blame) {
        let id = self.last_download();
        let sql = "UPDATE download SET state = 'failed', error = ?1, finished_at = ?2 WHERE id = ?3";
        // Two failures within an hour are a rule of their own: these are further apart.
        self.db().write().execute(sql, params![why, now() - 4000, id]).unwrap();
        self.state.indexers.download_failed(id, why, blame).unwrap();
    }

    async fn goes_on(&self) {
        self.state.settings.set("nightly.enabled", json!(false)).unwrap();
        assert!(self.state.file_rules.night_work().await.unwrap().over);
    }

    fn why_not(&self, item: i64, indexer: &str, name: &str) -> Option<String> {
        let releases = self.state.indexers.releases(item).unwrap();
        let found = releases.into_iter().find(|r| r.indexer_name.as_deref() == Some(indexer) && r.title == name);
        found.unwrap().rejected_reason
    }

    /// The names of what may be taken for an item, the best first.
    fn may_be_taken(&self, item: i64) -> Vec<String> {
        let releases = self.state.indexers.releases(item).unwrap();
        releases.into_iter().filter(|r| r.rejected_reason.is_none()).map(|r| r.title).collect()
    }
}

const NO_PEER: &str = "no peer answered, so the torrent could not be started";

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_no_peer_answered_for_is_not_taken_again_from_any_indexer() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese_show(1).await;
    let (one, two) = (w.torrent_site("One").await, w.torrent_site("Two").await);
    let dead = single(1);
    let other = dead.replace("TWO", "OTHER");
    // The second indexer gives only a link to the file, so its hash is not known.
    *one.lock().unwrap() = vec![(dead.clone(), Some('a'), Some(90))];
    *two.lock().unwrap() = vec![(dead.clone(), None, Some(80)), (other.clone(), Some('b'), Some(3))];
    w.night().await;
    assert_eq!(w.open(), [dead.clone()]);

    w.fails_as(NO_PEER, Blame::NoPeers);
    w.goes_on().await;
    assert_eq!(w.open(), [other.clone()], "the next best one comes, and not the same again");
    for indexer in ["One", "Two"] {
        let why = w.why_not(11, indexer, &dead);
        assert!(why.as_deref().is_some_and(|why| why.ends_with("tried again in 7 days")), "{indexer}: {why:?}");
    }
    // That fails too: nothing is left for tonight, and a new search brings neither back.
    w.fails_as(NO_PEER, Blame::NoPeers);
    w.goes_on().await;
    assert!(w.open().is_empty());
    w.run("UPDATE item SET night_at = NULL; UPDATE night_run SET started_at = started_at - 86400");
    w.night().await;
    assert!(w.open().is_empty());

    // After its rest it may be taken again, and at once when a person takes it off the blocklist.
    let entry = w.state.indexers.blocklist(10).unwrap().into_iter().find(|b| b.release_title == other).unwrap();
    w.state.indexers.unblock(entry.id).unwrap();
    assert_eq!(w.may_be_taken(11), [other.clone()]);
    w.run("UPDATE blocklist SET until = unixepoch() - 1");
    assert_eq!(w.may_be_taken(11), [dead.clone(), dead, other]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_film_does_not_take_a_dead_torrent_from_another_indexer() {
    let w = World::new().await;
    let (one, two) = (w.torrent_site("One").await, w.torrent_site("Two").await);
    let name = "Made.Up.Film.2020.1080p.WEB-DL.H.265-ONE".to_string();
    *one.lock().unwrap() = vec![(name.clone(), Some('a'), Some(90))];
    *two.lock().unwrap() = vec![(name.to_lowercase().replace('.', " "), Some('a'), Some(80))];
    w.night().await;
    assert_eq!(w.open().len(), 1);
    w.fails_as("nothing arrived for 30 minutes; nobody seems to seed it", Blame::NoPeers);
    assert!(w.open().is_empty());
    // Also when it is searched for again.
    w.state.indexers.search_item(1, 1).await.unwrap();
    assert!(w.open().is_empty());
    // Another torrent of the same name is another one.
    two.lock().unwrap()[0].1 = Some('c');
    w.state.indexers.search_item(1, 1).await.unwrap();
    assert_eq!(w.open().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_with_one_seeder_comes_after_the_others_of_its_quality() {
    let w = World::new().await;
    let (one, two) = (w.torrent_site("One").await, w.torrent_site("Two").await);
    // The library prefers the first site, and its release is a proper: that does not make up for it.
    let id = w.number("SELECT id FROM indexer WHERE name = 'One'");
    w.run(&format!("UPDATE library SET indexers = '[{id}]'"));
    let name = |source: &str, group: &str| format!("Made.Up.Film.2020.1080p.{source}.H.265-{group}");
    *one.lock().unwrap() = vec![
        (name("WEB-DL.PROPER", "LONE"), None, Some(1)),
        (name("WEB-DL", "NOBODY"), None, Some(0)),
        (name("BluRay", "BETTER"), None, Some(1)),
    ];
    *two.lock().unwrap() = vec![(name("WEB-DL", "SEEDED"), None, Some(2)), (name("WEB-DL", "SILENT"), None, None)];
    w.has(&[&name("WEB-DL", "USENET")]);
    w.state.indexers.search_only(1).await.unwrap();
    let order: Vec<String> = ["BETTER", "USENET", "SEEDED", "SILENT", "LONE"]
        .map(|group| w.may_be_taken(1).into_iter().find(|n| n.ends_with(group)).unwrap())
        .into();
    assert_eq!(w.may_be_taken(1), order, "the quality goes first, then Usenet, then who has seeders");
    let releases = w.state.indexers.releases(1).unwrap();
    let lone = releases.iter().find(|r| r.title.ends_with("LONE")).unwrap();
    assert!(lone.behind.as_deref().unwrap().starts_with("Comes after the others of its quality: "));
    let nobody = releases.iter().find(|r| r.title.ends_with("NOBODY")).unwrap();
    assert_eq!(nobody.rejected_reason.as_deref(), Some("It has no seeders"));
}
