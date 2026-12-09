//! Load every definition in a folder and say how many AlphaReign can use; with a definition id
//! and words, search that site and print what came back.
//!
//!   cargo run -p ar-cardigann --example check -- <folder>
//!   cargo run -p ar-cardigann --example check -- <folder> <id> <words...>

use std::collections::BTreeMap;

use ar_cardigann::{Definition, Query, search};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("give the folder of the definitions");
    let id = args.next();
    let words: Vec<String> = args.collect();

    let mut definitions = Vec::new();
    let mut unread = 0;
    for entry in std::fs::read_dir(&folder).expect("the folder can be read").flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "yml") {
            match std::fs::read_to_string(&path).ok().and_then(|text| Definition::parse(&text).ok()) {
                Some(definition) => definitions.push(definition),
                None => unread += 1,
            }
        }
    }
    match id {
        None => {
            let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
            let mut usable: BTreeMap<String, usize> = BTreeMap::new();
            for definition in &definitions {
                match definition.unsupported() {
                    Some(reason) => *reasons.entry(reason).or_default() += 1,
                    None => {
                        *usable.entry(format!("{} / sign-in {}", definition.access, definition.login)).or_default() += 1
                    }
                }
            }
            println!("{} definitions read, {unread} not read", definitions.len());
            println!("usable: {}", usable.values().sum::<usize>());
            for (kind, count) in usable {
                println!("  {count:4}  {kind}");
            }
            println!("not usable yet: {}", reasons.values().sum::<usize>());
            for (reason, count) in reasons {
                println!("  {count:4}  {reason}");
            }
        }
        Some(id) => {
            let definition = definitions.iter().find(|d| d.id == id).expect("no definition has that id");
            let query = Query { keywords: words.join(" "), kind: "search".into(), ..Default::default() };
            match search(definition, &BTreeMap::new(), None, &query).await {
                Ok(found) => {
                    println!("{}: {} releases", definition.name, found.len());
                    for release in found.iter().take(5) {
                        println!(
                            "  {} | {} MB | seeders {:?} | {} | {}",
                            release.title,
                            release.size_bytes / 1_048_576,
                            release.seeders,
                            release.published_at.map(|t| t.to_string()).unwrap_or_else(|| "no date".into()),
                            release.download.chars().take(60).collect::<String>()
                        );
                    }
                }
                Err(error) => println!("{}: {error}", definition.name),
            }
        }
    }
}
