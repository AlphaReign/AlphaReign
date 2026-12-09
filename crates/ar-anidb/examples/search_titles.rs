//! Searches AniDB's list of names, as Discover does. The list is kept in the folder given and
//! fetched only when it is not there or is a day old.
//!
//! cargo run -p ar-anidb --example search_titles -- /path/to/cache "frieren"

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let cache = args.next().expect("give a cache folder and the words to search for");
    let query = args.next().expect("give the words to search for");
    let titles = ar_anidb::titles::TitleIndex::new(std::path::Path::new(&cache)).get().await.expect("the list is read");
    println!("{} anime in the list", titles.len());
    for found in titles.search(&query, 12) {
        println!("{:>6}  {}{}", found.aid, found.name, found.english.map(|e| format!("  ({e})")).unwrap_or_default());
    }
}
