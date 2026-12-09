//! A stand-in indexer and news server for trying AlphaReign without real accounts.
//!
//! It "has" one release for whatever movie is searched, posts a file of the size
//! given on the command line, and prints the addresses to enter in AlphaReign.
//!
//!     cargo run -p ar-usenet --example fake_stack -- 18300 80
//!
//! The first argument is the indexer's port, the second the movie size in MB.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use ar_usenet::fake::{FakeServer, nzb_document};
use axum::Router;
use axum::extract::{Query, State};
use axum::routing::get;

struct Indexer {
    nzb: String,
    size: usize,
    port: u16,
}

async fn api(State(indexer): State<Arc<Indexer>>, Query(q): Query<HashMap<String, String>>) -> String {
    match q.get("t").map(String::as_str) {
        Some("caps") => "<caps><server title=\"AlphaReign fake indexer\"/></caps>".into(),
        Some("movie") | Some("search") => {
            // Name the release after what was asked for, so it passes AlphaReign's title check.
            let name = q.get("q").cloned().unwrap_or_else(|| "Heat 1995".into()).replace(' ', ".");
            let item = if q.get("t").map(String::as_str) == Some("movie") || q.contains_key("q") {
                format!(
                    "<item><title>{name}.1080p.BluRay.x264-FAKE</title><guid>fake-{name}</guid>\
                     <link>http://127.0.0.1:{}/get.nzb</link><pubDate>Wed, 21 Jan 2026 10:00:00 +0000</pubDate>\
                     <newznab:attr name=\"size\" value=\"{}\"/></item>",
                    indexer.port, indexer.size
                )
            } else {
                String::new()
            };
            // An id search gives nothing, so AlphaReign falls back to the name search above.
            let item = if q.get("t").map(String::as_str) == Some("movie") { String::new() } else { item };
            format!("<rss xmlns:newznab=\"x\"><channel>{item}</channel></rss>")
        }
        _ => "<error code=\"202\" description=\"No such function\"/>".into(),
    }
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().and_then(|a| a.parse().ok()).unwrap_or(18300);
    let megabytes: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(80);
    let size = megabytes * 1024 * 1024;

    let data: Vec<u8> = (0..size).map(|i| (i as u8).wrapping_mul(131).wrapping_add((i >> 11) as u8)).collect();
    let mut news = FakeServer { login: Some(("alphareign".into(), "fake-password".into())), ..Default::default() };
    let movie = news.post("fake.movie.mkv", &data, 700_000);
    let nfo = news.post("fake.movie.nfo", b"a stand-in release", 700_000);
    let nzb = nzb_document(&[&movie.nzb_entry, &nfo.nzb_entry], None);
    let (_news, news_addr) = news.start().await;

    let indexer = Arc::new(Indexer { nzb, size, port });
    let app = Router::new()
        .route("/api", get(api))
        .route("/get.nzb", get(|State(indexer): State<Arc<Indexer>>| async move { indexer.nzb.clone() }))
        .with_state(indexer);
    let listener =
        tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).await.expect("bind the indexer port");
    println!("indexer: http://127.0.0.1:{port}  (any API key)");
    println!("news server: 127.0.0.1 port {}  no TLS  user alphareign  password fake-password", news_addr.port());
    println!("release: {megabytes} MB in {} articles", movie.message_ids.len());
    axum::serve(listener, app).await.expect("serve");
}
