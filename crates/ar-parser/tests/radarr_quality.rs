//! AlphaReign's quality reading against the release names Radarr tests its own parser with.

use ar_parser::parse_quality;

#[test]
fn radarr_quality_names() {
    let data = include_str!("data/radarr_quality.tsv");
    let mut wrong = Vec::new();
    let mut total = 0;
    for line in data.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let (expected, name) = line.split_once('\t').expect("quality<TAB>name");
        total += 1;
        let got = parse_quality(name);
        if got != expected {
            wrong.push(format!("{expected:<13} got {got:<13} {name}"));
        }
    }
    assert!(total > 200, "the data file is missing rows ({total})");
    assert!(wrong.is_empty(), "{} of {total} names read differently:\n{}", wrong.len(), wrong.join("\n"));
}
