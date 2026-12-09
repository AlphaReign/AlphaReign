//! Reads the titles of every Sonarr, Radarr and Shoko saved in a database and prints what
//! each has, to try the import's reading against real apps. Only GET calls; nothing is saved.
//!
//! cargo run -p ar-sources --example read_apps -- /path/to/a/copy/of/alphareign.db

use ar_sources::Connections;

#[tokio::main]
async fn main() {
    let path = std::env::args().nth(1).expect("give the path of a database");
    let db = ar_db::Db::open(std::path::Path::new(&path)).expect("the database opens");
    for source in Connections::new(db).list().expect("the connections are read") {
        let label = format!("{} ({})", source.kind, source.name);
        let client = match source.client() {
            Ok(client) => client,
            Err(error) => {
                println!("{label}: {error}");
                continue;
            }
        };
        match client.check().await {
            Ok(version) => println!("{label}: answers, version {version}"),
            Err(error) => {
                println!("{label}: does not answer: {error}");
                continue;
            }
        }
        match client.titles().await {
            Ok(titles) => {
                let count = |test: &dyn Fn(&ar_sources::AppTitle) -> bool| titles.iter().filter(|t| test(t)).count();
                println!(
                    "  {} titles: {} series, {} movies, {} anime, {} looked out for",
                    titles.len(),
                    count(&|t| t.series),
                    count(&|t| !t.series),
                    count(&|t| t.anime),
                    count(&|t| t.monitored),
                );
                println!(
                    "  ids: {} with TMDB, {} with only TVDB or IMDb, {} with none (these cannot come in)",
                    count(&|t| t.tmdb.is_some()),
                    count(&|t| t.tmdb.is_none() && (t.tvdb.is_some() || t.imdb.is_some())),
                    count(&|t| t.tmdb.is_none() && t.tvdb.is_none() && t.imdb.is_none()),
                );
                // What the list that ties AniDB anime to TVDB series adds for titles with no other id.
                let bare: Vec<i64> = titles
                    .iter()
                    .filter(|t| t.tmdb.is_none() && t.tvdb.is_none() && t.imdb.is_none())
                    .filter_map(|t| t.anidb)
                    .collect();
                if !bare.is_empty() {
                    let cache = std::path::Path::new(&path).parent().unwrap().join("cache");
                    std::fs::create_dir_all(&cache).unwrap();
                    match ar_anidb::mapping::AnimeList::load(&cache).await {
                        Ok(list) => {
                            let tied = bare
                                .iter()
                                .filter(|aid| list.place(**aid).is_some_and(|p| p.tvdb_id.parse::<i64>().is_ok()))
                                .count();
                            println!(
                                "  by AniDB id alone: {}, of which the anime list ties {tied} to a TVDB series",
                                bare.len()
                            );
                        }
                        Err(error) => println!("  the anime list could not be read: {error}"),
                    }
                }
                let mut folders: Vec<&str> = titles.iter().filter_map(|t| t.root_folder.as_deref()).collect();
                folders.sort_unstable();
                folders.dedup();
                println!("  folders: {folders:?}");
            }
            Err(error) => println!("  the titles could not be read: {error}"),
        }
    }
}
