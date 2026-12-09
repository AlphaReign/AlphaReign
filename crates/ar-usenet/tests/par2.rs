//! The built-in par2 repair, against a small set made with par2cmdline:
//! two data files of 30 000 and 18 000 bytes, blocks of 2048 bytes, 6 recovery blocks.

use std::path::{Path, PathBuf};

use ar_usenet::post;

const FILES: [&str; 4] = ["movie.par2", "movie.vol0+6.par2", "movie.part1.bin", "movie.part2.bin"];

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/par2")
}

/// A fresh copy of the set in a folder of its own.
fn copy_set(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "alphareign-par2-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for file in FILES {
        std::fs::copy(fixture().join(file), dir.join(file)).unwrap();
    }
    dir
}

fn same_as_original(dir: &Path, file: &str) -> bool {
    std::fs::read(dir.join(file)).unwrap() == std::fs::read(fixture().join(file)).unwrap()
}

#[tokio::test]
async fn whole_files_need_no_repair() {
    let dir = copy_set("whole");
    post::repair(&dir).await.unwrap();
    assert!(same_as_original(&dir, "movie.part1.bin") && same_as_original(&dir, "movie.part2.bin"));
}

#[tokio::test]
async fn damaged_blocks_in_two_files_are_mended() {
    let dir = copy_set("damaged");
    let mut first = std::fs::read(dir.join("movie.part1.bin")).unwrap();
    // Holes in three different blocks of the first file, as a lost article leaves them.
    for start in [100usize, 9_000, 20_000] {
        first[start..start + 700].fill(0);
    }
    std::fs::write(dir.join("movie.part1.bin"), first).unwrap();
    let mut second = std::fs::read(dir.join("movie.part2.bin")).unwrap();
    second[5_000..5_300].fill(0xff);
    std::fs::write(dir.join("movie.part2.bin"), second).unwrap();

    post::repair(&dir).await.unwrap();
    assert!(same_as_original(&dir, "movie.part1.bin"));
    assert!(same_as_original(&dir, "movie.part2.bin"));
}

#[tokio::test]
async fn more_holes_than_recovery_blocks_is_an_error_that_says_so() {
    let dir = copy_set("toomuch");
    let whole = std::fs::read(dir.join("movie.part2.bin")).unwrap();
    // The download writes each file at its full size, so a lost article is a run of zeros.
    // Seven empty blocks are one more than the six recovery blocks can mend.
    let mut holed = whole.clone();
    holed[..7 * 2048].fill(0);
    std::fs::write(dir.join("movie.part2.bin"), &holed).unwrap();
    let error = post::repair(&dir).await.unwrap_err();
    assert!(error.contains("too much is missing"), "{error}");

    // With six empty blocks the repair works.
    holed[..2048].copy_from_slice(&whole[..2048]);
    std::fs::write(dir.join("movie.part2.bin"), &holed).unwrap();
    post::repair(&dir).await.unwrap();
    assert!(same_as_original(&dir, "movie.part2.bin"));
}

#[tokio::test]
async fn files_with_hidden_names_get_their_names_back() {
    let dir = copy_set("hidden");
    std::fs::rename(dir.join("movie.part1.bin"), dir.join("a8f3c1d2e4")).unwrap();
    std::fs::rename(dir.join("movie.part2.bin"), dir.join("0b7e9914aa.bin")).unwrap();
    assert_eq!(post::restore_names(&dir), 2);
    assert!(same_as_original(&dir, "movie.part1.bin") && same_as_original(&dir, "movie.part2.bin"));
    // Nothing is left to rename, and the set is whole.
    assert_eq!(post::restore_names(&dir), 0);
    post::repair(&dir).await.unwrap();
}
