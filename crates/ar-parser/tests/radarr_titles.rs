//! AlphaReign's movie title and year reading against the names Radarr tests its own parser with.
//!
//! Titles are compared the way the search rules compare them: without case,
//! punctuation or a leading article.

use ar_parser::{normalize_title, parse_movie};

#[test]
fn radarr_movie_titles_and_years() {
    let data = include_str!("data/radarr_titles.tsv");
    let mut wrong = Vec::new();
    let mut total = 0;
    for line in data.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        let (name, title) = (fields[1], fields[2]);
        let year: Option<i32> = fields.get(3).and_then(|y| y.parse().ok());
        total += 1;
        let parsed = parse_movie(name);
        let got_title = parsed.as_ref().map(|p| p.title.clone()).unwrap_or_default();
        // A row that only checks the year has no expected title.
        let title_ok = title.is_empty() || normalize_title(&got_title) == normalize_title(title);
        let year_ok = year.is_none() || parsed.as_ref().and_then(|p| p.year) == year;
        if !title_ok || !year_ok {
            wrong.push(format!(
                "want {title:?} {year:?}, got {got_title:?} {:?}  <- {name}",
                parsed.and_then(|p| p.year)
            ));
        }
    }
    assert!(total >= 50, "the data file is missing rows ({total})");
    assert!(wrong.is_empty(), "{} of {total} names read differently:\n{}", wrong.len(), wrong.join("\n"));
}
