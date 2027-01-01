use super::*;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("alphareign-content-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|e| name_of(&e.unwrap().path())).collect();
    names.sort();
    names
}

/// The beginning of a Matroska file with a title in it.
fn matroska(title: &str) -> Vec<u8> {
    let mut bytes = vec![0x1a, 0x45, 0xdf, 0xa3, 0x88, 0x42, 0x82, 0x85, b'm', b'a', b't', b'r', b'o'];
    // A segment of unknown length, an empty space, then what is said of the file: a scale and the title.
    bytes.extend([0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    bytes.extend([0xec, 0x83, 0, 0, 0]);
    let mut info = vec![0x2a, 0xd7, 0xb1, 0x83, 0x0f, 0x42, 0x40, 0x7b, 0xa9, 0x80 | title.len() as u8];
    info.extend(title.as_bytes());
    bytes.extend([0x15, 0x49, 0xa9, 0x66, 0x40, info.len() as u8]);
    bytes.extend(info);
    bytes.extend([0x16, 0x54, 0xae, 0x6b, 0x80]);
    bytes.extend([0x55; 200]);
    bytes
}

/// A RAR5 volume: a number of it, or none for an archive in one file.
fn rar5(volume: Option<u8>) -> Vec<u8> {
    let mut bytes = b"Rar!\x1a\x07\x01\x00".to_vec();
    let body: &[u8] = match volume {
        None => &[1, 0, 0],
        Some(0) => &[1, 0, 1],
        Some(number) => &[1, 0, 3, number],
    };
    bytes.extend([0, 0, 0, 0, body.len() as u8]);
    bytes.extend(body);
    bytes.extend([0; 40]);
    bytes
}

#[test]
fn the_first_bytes_say_what_a_file_is() {
    let mut stream = vec![0u8; 800];
    (0..4).for_each(|n| stream[n * 188] = 0x47);
    for (bytes, kind) in [
        (&matroska("x")[..], Kind::Video("mkv")),
        (b"\x1a\x45\xdf\xa3\x9f\x42\x82\x84webm", Kind::Video("webm")),
        (b"\0\0\0\x20ftypisom", Kind::Video("mp4")),
        (b"\0\0\0\x20ftypM4A ", Kind::Audio),
        (b"RIFF\x10\0\0\0AVI LIST", Kind::Video("avi")),
        (b"RIFF\x10\0\0\0WAVEfmt ", Kind::Audio),
        (&stream, Kind::Video("ts")),
        (&rar5(None), Kind::Rar),
        (b"7z\xbc\xaf\x27\x1c\0\x04", Kind::SevenZip),
        (b"PAR2\0PKT....", Kind::Par2),
        (b"PK\x03\x04....", Kind::Zip),
        (b"fLaC\0\0\0\x22", Kind::Audio),
        (b"nothing that is known", Kind::Unknown),
        (b"", Kind::Unknown),
    ] {
        assert_eq!(kind_of(bytes), kind, "{bytes:?}");
    }
}

#[test]
fn the_title_in_a_matroska_file_is_read_and_a_broken_one_does_no_harm() {
    let whole = matroska("Made Up Show - S01E07 - Name");
    assert_eq!(matroska_title(&whole).as_deref(), Some("Made Up Show - S01E07 - Name"));
    for end in 0..whole.len() {
        let _ = matroska_title(&whole[..end]);
    }
    for place in 0..80 {
        for byte in [0, 1, 0x7f, 0x80, 0xff] {
            let mut wrong = whole.clone();
            wrong[place] = byte;
            let _ = matroska_title(&wrong);
        }
    }
    assert_eq!(matroska_title(b"Rar!"), None);
}

#[test]
fn a_title_begins_with_the_number_of_an_episode_or_with_a_number_of_its_name() {
    for (title, number) in [
        ("Episode 5", Some(5)),
        ("Episode 05: Name", Some(5)),
        ("05 - Name", Some(5)),
        ("E12 Name", Some(12)),
        ("7", Some(7)),
        ("12 Made Up Men", None),
        ("Evening 5", None),
        ("2001 - Name", None),
        ("Name", None),
    ] {
        assert_eq!(leading_number(title), number, "{title}");
    }
}

#[test]
fn what_ends_in_a_number_is_told_from_a_name_with_an_ending() {
    assert_eq!(numbered("Made Up [1080p][ONE].part07"), Some(("Made Up [1080p][ONE]", 7)));
    assert_eq!(numbered("made.up.mkv.001"), Some(("made.up.mkv", 1)));
    assert_eq!(numbered("made.up.x264"), None);
    for (name, says) in [
        ("a.mkv", true),
        ("a.r07", true),
        ("a.7z.002", true),
        ("a.part01.rar", true),
        ("a.nfo", true),
        ("a.part01", false),
        ("a.mkv.001", false),
        ("a.bin", false),
        ("0f3a9c", false),
    ] {
        assert_eq!(says_what_it_is(name), says, "{name}");
    }
}

const PACK: &str = "[Group] Made Up Show (2023) - S01 [Bluray-1080p][HEVC]";

#[test]
fn videos_without_an_ending_get_one_and_the_episode_they_say_they_are() {
    let dir = folder("videos");
    let part = |n: u32| format!("{PACK}.part{n:02}");
    for n in 1..=4 {
        std::fs::write(dir.join(part(n)), matroska(["", "05 - Name", "Name", "S01E09"][n as usize - 1])).unwrap();
    }
    std::fs::write(dir.join("made up.nfo"), "words").unwrap();
    // The articles of the first know its name; the third says nothing anywhere.
    let inner =
        HashMap::from([(part(1), "Made.Up.Show.S01E02.1080p-ONE.mkv".to_string()), (part(3), "0f3a9c".to_string())]);
    assert_eq!(name_files(&dir, &inner, PACK).unwrap(), 4);
    assert_eq!(
        names(&dir),
        [
            "Made Up Show 2023 - S01E05.mkv",
            "Made.Up.Show.S01E02.1080p-ONE.mkv",
            "S01E09.mkv",
            &format!("{}.mkv", part(3)),
            "made up.nfo",
        ]
    );
    // Once is enough.
    assert_eq!(name_files(&dir, &HashMap::new(), PACK).unwrap(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_name_that_two_videos_share_says_nothing() {
    let dir = folder("shared");
    for n in 1..=2 {
        std::fs::write(dir.join(format!("abc.part{n:02}")), matroska("Made Up Show - S01E01")).unwrap();
    }
    name_files(&dir, &HashMap::new(), PACK).unwrap();
    assert_eq!(names(&dir), ["abc.part01.mkv", "abc.part02.mkv"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn volumes_of_an_archive_are_put_in_order_and_archives_for_themselves_are_kept_apart() {
    let dir = folder("volumes");
    for (name, number) in [("zz", 0), ("kk", 1), ("aa", 2)] {
        std::fs::write(dir.join(name), rar5(Some(number))).unwrap();
    }
    name_files(&dir, &HashMap::new(), PACK).unwrap();
    assert_eq!(names(&dir), ["archive.part01.rar", "archive.part02.rar", "archive.part03.rar"]);
    assert_eq!(std::fs::read(dir.join("archive.part03.rar")).unwrap(), rar5(Some(2)));
    std::fs::remove_dir_all(&dir).unwrap();

    // Each of them is an archive: as ".part02.rar" the second would not be opened.
    let dir = folder("alone");
    for n in 1..=2 {
        std::fs::write(dir.join(format!("made up.part{n:02}")), rar5(None)).unwrap();
    }
    name_files(&dir, &HashMap::new(), PACK).unwrap();
    assert_eq!(names(&dir), ["made up 01.rar", "made up 02.rar"]);
    assert_eq!(crate::post::archives(&dir).len(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_cut_into_pieces_is_put_together_and_videos_side_by_side_are_not() {
    let dir = folder("pieces");
    let whole = [matroska("x"), vec![0x33; 700]].concat();
    for (n, piece) in whole.chunks(300).enumerate() {
        std::fs::write(dir.join(format!("made.up.mkv.{:03}", n + 1)), piece).unwrap();
    }
    name_files(&dir, &HashMap::new(), "Made.Up.Film.2020.1080p").unwrap();
    assert_eq!(names(&dir), ["made.up.mkv"]);
    assert_eq!(std::fs::read(dir.join("made.up.mkv")).unwrap(), whole);
    std::fs::remove_dir_all(&dir).unwrap();

    let dir = folder("cut-7z");
    std::fs::write(dir.join("a.part1"), b"7z\xbc\xaf\x27\x1c1234").unwrap();
    std::fs::write(dir.join("a.part2"), b"12345").unwrap();
    name_files(&dir, &HashMap::new(), "Made.Up.Film.2020.1080p").unwrap();
    assert_eq!(names(&dir), ["a.7z.001", "a.7z.002"]);
    std::fs::remove_dir_all(&dir).unwrap();

    // A later piece that is larger, or one that is missing: nothing is put together.
    let dir = folder("no-pieces");
    for (name, size) in [("b.001", 0), ("b.003", 50), ("c.001", 0), ("c.002", 900)] {
        let bytes = if size == 0 { matroska("x") } else { vec![0x33; size] };
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    name_files(&dir, &HashMap::new(), "Made.Up.Film.2020.1080p").unwrap();
    assert_eq!(names(&dir), ["b.001.mkv", "b.003", "c.001.mkv", "c.002"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_two_and_three_files_that_end_in_a_number_do_no_harm() {
    for name in ["Made Up 2", "x.part01", "x.001", "1", "Made Up 18446744073709551615"] {
        let dir = folder("one-piece");
        std::fs::write(dir.join(name), matroska("")).unwrap();
        name_files(&dir, &HashMap::new(), "Made.Up.Film.2020.1080p-ONE").unwrap();
        assert_eq!(names(&dir), [format!("{name}.mkv")]);
    }
    // The same of a file that begins like nothing that is known, and with very high numbers.
    let dir = folder("one-unknown");
    std::fs::write(dir.join("x.part01"), [7; 50]).unwrap();
    std::fs::write(dir.join("y.18446744073709551614"), [7; 50]).unwrap();
    std::fs::write(dir.join("y.18446744073709551615"), [7; 50]).unwrap();
    assert_eq!(name_files(&dir, &HashMap::new(), "x").unwrap(), 0);
    for many in [2, 3] {
        let dir = folder("some-pieces");
        let video = matroska("");
        std::fs::write(dir.join("x.001"), &video).unwrap();
        for n in 2..=many {
            // Only the last may be shorter.
            let size = if n == many { video.len() / 2 } else { video.len() };
            std::fs::write(dir.join(format!("x.{n:03}")), vec![7; size]).unwrap();
        }
        name_files(&dir, &HashMap::new(), "x").unwrap();
        assert_eq!(names(&dir), ["x.mkv"]);
        let size = std::fs::metadata(dir.join("x.mkv")).unwrap().len() as usize;
        assert_eq!(size, video.len() * (many - 1) + video.len() / 2);
    }
}

fn begins(dir: &Path, name: &str, bytes: Option<&[u8]>) -> Beginning {
    let path = bytes.map(|bytes| {
        std::fs::write(dir.join(name), bytes).unwrap();
        dir.join(name)
    });
    Beginning { name: name.into(), inner: Some(name.into()), path, bytes: 200 * 1024 * 1024 }
}

#[test]
fn a_post_is_judged_by_how_its_files_begin() {
    let dir = folder("look");
    let nothing = [0x91; 64];
    let many =
        |bytes: Option<&[u8]>| (1..=3).map(|n| begins(&dir, &format!("x.part{n:02}"), bytes)).collect::<Vec<_>>();
    let nfo = begins(&dir, "x.nfo", Some(b"words"));

    let look_at = |files: &[Beginning]| look(files, PACK, false);
    let useless = look_at(&[many(Some(&nothing)), vec![nfo.clone()]].concat());
    assert_eq!(useless.useless.as_deref(), Some("none of its 3 files begins like a video or an archive"));
    // One whose beginning is not to be had leaves it open, and so does a name or a recovery file.
    for one in [
        begins(&dir, "y", None),
        begins(&dir, "y.mkv", Some(&nothing)),
        begins(&dir, "y.r00", Some(&nothing)),
        begins(&dir, "y", Some(b"PAR2\0PKT")),
        begins(&dir, "y", Some(&rar5(Some(4)))),
    ] {
        assert_eq!(look_at(&[many(Some(&nothing)), vec![one.clone()]].concat()).useless, None, "{one:?}");
    }
    // A season of videos that do not say which episode they are is of no use; a film, or one video, is.
    let silent = matroska("Name");
    let videos = many(Some(&silent));
    let pack = look_at(&videos);
    assert_eq!(pack.useless.as_deref(), Some("none of its 3 videos says which episode it is"));
    assert_eq!(look_at(&videos[..1]).useless, None);
    assert_eq!(look(&videos, "Made.Up.Film.2020.1080p", false).useless, None);
    // With what they say, the names are known before the rest is fetched.
    let said: Vec<Beginning> =
        (1..=3).map(|n| begins(&dir, &format!("z.part{n:02}"), Some(&matroska(&format!("Episode {n}"))))).collect();
    let known = look_at(&said);
    assert_eq!(
        known.videos,
        ["Made Up Show 2023 - S01E01.mkv", "Made Up Show 2023 - S01E02.mkv", "Made Up Show 2023 - S01E03.mkv"]
    );
    assert!(known.all_known && known.useless.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}
