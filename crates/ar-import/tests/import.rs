//! Importing a finished download into a library.

use std::fs::File;
use std::path::{Path, PathBuf};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_import::{ImportError, Importer};
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, Lifecycle};

struct World {
    db: Db,
    jobs: Jobs,
    catalog: Catalog,
    lifecycle: Lifecycle,
    importer: Importer,
    data_dir: PathBuf,
    download: i64,
    folder: PathBuf,
}

/// A sparse file: the size counts, the content does not.
fn file(path: &Path, bytes: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().set_len(bytes).unwrap();
}

const MB: u64 = 1024 * 1024;

thread_local! {
    /// The address of a stand-in for MusicBrainz, for the test that needs one.
    static MUSICBRAINZ: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// A stand-in for MusicBrainz that says every album has one edition of `tracks` tracks.
fn musicbrainz_with(tracks: usize) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request);
            let body = format!(r#"{{"releases":[{{"media":[{{"track-count":{tracks}}}]}}]}}"#);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    address
}

/// A made-up video check: a file whose name says "broken" cannot be read, any other can.
fn check_by_name() -> ar_import::facts::CheckVideo {
    std::sync::Arc::new(|path: PathBuf| {
        Box::pin(async move {
            if path.to_string_lossy().contains("broken") {
                ar_import::facts::VideoCheck::Unreadable("Invalid data found when processing input".into())
            } else {
                ar_import::facts::VideoCheck::Readable
            }
        })
    })
}

fn world(title: &str, release: &str) -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    // MusicBrainz is asked how many tracks an album has. Tests never go out on the internet:
    // nothing listens at this address unless a test puts a stand-in there.
    let music = MUSICBRAINZ.with(|address| address.borrow().clone()).unwrap_or_else(|| "http://127.0.0.1:1".into());
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir)
        .with_musicbrainz(ar_catalog::musicbrainz::MusicBrainz::with_base(&music, std::time::Duration::ZERO));
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    // The files here are sparse stand-ins: the video check is told by a file's name.
    let importer =
        Importer::new(db.clone(), jobs.clone(), catalog.clone(), lifecycle.clone()).with_video_check(check_by_name());
    let library = catalog.create_library("Movies", "movie", "keep", 1).unwrap().id;
    let download = {
        let conn = db.write();
        conn.execute("INSERT INTO user (username, role, created_at) VALUES ('ana', 'user', 1)", []).unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('movie', ?1, ?2, ?2, 1995, ?3)",
            params![library, title, now()],
        )
        .unwrap();
        conn.execute("INSERT INTO item (title_id, kind, state_changed_at) VALUES (1, 'movie', ?1)", [now()]).unwrap();
        conn.execute(
            "INSERT INTO download (item_id, protocol, name, state, folder, created_at) VALUES (1, 'usenet', ?1, 'importing', '1-x', ?2)",
            params![release, now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    lifecycle.request_title(1, false, 1).unwrap();
    lifecycle.transition(1, ItemState::Downloading, None).unwrap();
    let folder = data_dir.join("downloads/usenet/1-x");
    std::fs::create_dir_all(&folder).unwrap();
    World { db, jobs, catalog, lifecycle, importer, data_dir, download, folder }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_movie_is_named_moved_and_recorded() {
    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    file(&w.folder.join("abc123/heat.1080p-grp.mkv"), 900 * MB);
    file(&w.folder.join("abc123/sample/heat-sample.mkv"), 20 * MB);
    file(&w.folder.join("abc123/heat.nfo"), 1024);

    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Heat (1995)/Heat (1995) Bluray-1080p.mkv");
    assert_eq!((imported.size_bytes, imported.quality.as_deref()), (900 * MB, Some("Bluray-1080p")));

    let on_disk = w.data_dir.join("libraries/Movies").join(&imported.path);
    assert_eq!(std::fs::metadata(&on_disk).unwrap().len(), 900 * MB);
    assert!(!w.folder.exists(), "the download folder, sample and all, is removed");
    assert_eq!(w.lifecycle.item_state(1).unwrap(), ItemState::OnDisk);

    let title = w.catalog.title(1).unwrap();
    assert_eq!(title.files.len(), 1);
    assert_eq!(title.files[0].release_name.as_deref(), Some("Heat.1995.1080p.BluRay.x264-GRP"));
    let state: String =
        w.db.read().unwrap().query_row("SELECT state FROM download WHERE id = ?1", [w.download], |r| r.get(0)).unwrap();
    assert_eq!(state, "imported");
    assert!(w.jobs.list(20).unwrap().iter().any(|j| j.kind == "library_changed"));
    assert_eq!(w.lifecycle.history(1).unwrap()[0].kind, "imported");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_with_only_a_sample_or_no_video_is_unusable() {
    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    file(&w.folder.join("heat-sample.mkv"), 30 * MB);
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(matches!(&error, ImportError::Unusable(m) if m.contains("sample")), "{error}");
    assert_eq!(w.lifecycle.item_state(1).unwrap(), ItemState::Downloading, "the caller decides what happens next");

    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    file(&w.folder.join("setup.exe"), 900 * MB);
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(matches!(&error, ImportError::Unusable(m) if m.contains("no video")), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_with_awkward_characters_and_an_unreadable_release_name() {
    let w = world("Mission: Impossible", "some obfuscated name");
    file(&w.folder.join("a1b2c3.mp4"), 700 * MB);
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Mission - Impossible (1995)/Mission - Impossible (1995).mp4");
    assert_eq!(imported.quality, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_item_is_not_imported() {
    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    file(&w.folder.join("heat.mkv"), 900 * MB);
    w.lifecycle.cancel_request(1, false, 1).unwrap();
    assert!(w.importer.import_download(w.download, &w.folder).await.is_err());
    assert!(!w.folder.exists());
    assert!(std::fs::read_dir(w.data_dir.join("libraries/Movies")).unwrap().next().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_chosen_by_hand_is_imported_whatever_the_item_stands_at() {
    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    file(&w.folder.join("heat.mkv"), 900 * MB);
    // A search gave up on the item in between; the person's choice still counts.
    w.db.write().execute("UPDATE item SET state = 'unavailable' WHERE id = 1", []).unwrap();
    w.db.write().execute("UPDATE download SET by_hand = 1 WHERE id = ?1", [w.download]).unwrap();
    w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(w.lifecycle.item_state(1).unwrap(), ItemState::OnDisk);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_goes_into_its_season_folder() {
    let w = world("Heat", "Dark.S01E02.1080p.WEB.H264-GRP");
    let series_library = w.catalog.create_library("Shows", "series", "keep", 1).unwrap().id;
    // Turn the fixture's item into episode 2 of season 1 of a series.
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'series', name = 'Dark', year = 2017, library_id = ?1 WHERE id = 1",
            [series_library],
        )
        .unwrap();
        conn.execute("UPDATE item SET kind = 'episode', season_number = 1, episode_number = 2, name = 'Lies: Part 2?' WHERE id = 1", []).unwrap();
    }
    // An episode can be far smaller than a movie.
    file(&w.folder.join("dark.s01e02.mkv"), 40 * MB);

    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Dark (2017)/Season 01/Dark (2017) - S01E02 - Lies - Part 2 WEB-1080p.mkv");
    assert!(w.data_dir.join("libraries/Shows").join(&imported.path).is_file());
    assert_eq!(w.lifecycle.item_state(1).unwrap(), ItemState::OnDisk);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_without_season_folders_keeps_episodes_in_the_series_folder() {
    let w = world("Heat", "Dark.S01E02.1080p.WEB.H264-GRP");
    let library = w.catalog.create_library("Flat", "anime", "keep", 1).unwrap().id;
    w.catalog.set_season_folders(library, false).unwrap();
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'series', name = 'Dark', year = 2017, library_id = ?1 WHERE id = 1",
            [library],
        )
        .unwrap();
        conn.execute(
            "UPDATE item SET kind = 'episode', season_number = 1, episode_number = 2, name = 'Lies' WHERE id = 1",
            [],
        )
        .unwrap();
    }
    file(&w.folder.join("dark.s01e02.mkv"), 40 * MB);

    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Dark (2017)/Dark (2017) - S01E02 - Lies WEB-1080p.mkv");
    assert!(w.data_dir.join("libraries/Flat").join(&imported.path).is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_replaces_the_file_that_was_on_disk() {
    let w = world("Heat", "Heat.1995.720p.WEB-DL.x264-OLD");
    file(&w.folder.join("heat.mkv"), 300 * MB);
    let first = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(first.path, "Heat (1995)/Heat (1995) WEB-720p.mkv");
    let library = w.data_dir.join("libraries/Movies");

    // A better release arrives as an upgrade while the item is on disk.
    let upgrade = {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO download (item_id, protocol, name, state, folder, created_at, is_upgrade)
             VALUES (1, 'usenet', 'Heat.1995.1080p.BluRay.x264-NEW', 'importing', '2-y', ?1, 1)",
            [now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let folder = w.data_dir.join("downloads/usenet/2-y");
    file(&folder.join("heat.1080p.mkv"), 900 * MB);
    let second = w.importer.import_download(upgrade, &folder).await.unwrap();

    assert_eq!(second.path, "Heat (1995)/Heat (1995) Bluray-1080p.mkv");
    assert!(library.join(&second.path).is_file());
    assert!(!library.join(&first.path).exists(), "the old file is removed");
    assert_eq!(w.lifecycle.item_state(1).unwrap(), ItemState::OnDisk);
    let title = w.catalog.title(1).unwrap();
    let live: Vec<_> = title.files.iter().filter(|f| f.deleted_at.is_none()).collect();
    assert_eq!((live.len(), live[0].quality.as_deref()), (1, Some("Bluray-1080p")));
    assert_eq!(w.lifecycle.history(1).unwrap()[0].message, "Upgraded to Heat (1995) Bluray-1080p.mkv");

    // A normal download for an item that is already on disk is still refused.
    let stray = {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO download (item_id, protocol, name, state, folder, created_at) VALUES (1, 'usenet', 'Heat.1995.720p.HDTV-X', 'importing', '3-z', ?1)",
            [now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let folder = w.data_dir.join("downloads/usenet/3-z");
    file(&folder.join("heat.mkv"), 300 * MB);
    assert!(w.importer.import_download(stray, &folder).await.is_err());
}

/// Turn the fixture into season 1 of a series with episodes 1 to 5; the download is for episode 1.
/// Episode 4 is on disk already and episode 5 was watched and deleted.
fn make_series(w: &World) -> i64 {
    let library = w.catalog.create_library("Shows", "series", "keep", 1).unwrap().id;
    let conn = w.db.write();
    conn.execute(
        "UPDATE title SET kind = 'series', name = 'Dark', year = 2017, library_id = ?1 WHERE id = 1",
        [library],
    )
    .unwrap();
    conn.execute(
        "UPDATE item SET kind = 'episode', season_number = 1, episode_number = 1, name = 'Secrets' WHERE id = 1",
        [],
    )
    .unwrap();
    for (number, state) in [(2, "wanted"), (3, "not_on_disk"), (4, "on_disk"), (5, "deleted")] {
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at)
             VALUES (1, 'episode', 1, ?1, ?2, ?3)",
            params![number, state, now()],
        )
        .unwrap();
    }
    library
}

fn state_of(w: &World, episode: i64) -> String {
    w.db.read()
        .unwrap()
        .query_row("SELECT state FROM item WHERE title_id = 1 AND episode_number = ?1", [episode], |r| r.get(0))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_season_pack_puts_each_episode_that_has_no_file_on_disk() {
    let w = world("Heat", "Dark.S01.1080p.WEB.H264-GRP");
    make_series(&w);
    for number in 1..=5 {
        file(&w.folder.join(format!("Dark.S01.1080p.WEB.H264-GRP/dark.s01e0{number}.1080p.web.h264-grp.mkv")), 40 * MB);
    }
    // A file of another season and a sample do not belong.
    file(&w.folder.join("dark.s02e01.mkv"), 40 * MB);
    file(&w.folder.join("sample-dark.s01e01.mkv"), 40 * MB);

    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Dark (2017)/Season 01/Dark (2017) - S01E01 - Secrets WEB-1080p.mkv");
    let season = w.data_dir.join("libraries/Shows/Dark (2017)/Season 01");
    let mut files: Vec<String> =
        std::fs::read_dir(&season).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(
        files,
        [
            "Dark (2017) - S01E01 - Secrets WEB-1080p.mkv",
            "Dark (2017) - S01E02 WEB-1080p.mkv",
            "Dark (2017) - S01E03 WEB-1080p.mkv"
        ]
    );
    // Episodes 1 to 3 are on disk; 4 kept its own file and 5 stays deleted.
    assert_eq!([1, 2, 3, 4, 5].map(|n| state_of(&w, n)), ["on_disk", "on_disk", "on_disk", "on_disk", "deleted"]);
    assert!(!w.folder.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_without_the_episode_it_was_taken_for_is_unusable() {
    let w = world("Heat", "Dark.S01.1080p.WEB.H264-GRP");
    make_series(&w);
    file(&w.folder.join("dark.s01e02.mkv"), 40 * MB);
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(matches!(&error, ImportError::Unusable(why) if why.contains("episode 1")), "{error}");
    assert_eq!(state_of(&w, 2), "wanted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_with_two_episodes_is_recorded_for_both() {
    let w = world("Heat", "Dark.S01E01E02.1080p.WEB.H264-GRP");
    make_series(&w);
    file(&w.folder.join("dark.s01e01e02.1080p.web.mkv"), 80 * MB);

    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Dark (2017)/Season 01/Dark (2017) - S01E01-E02 WEB-1080p.mkv");
    assert_eq!([1, 2].map(|n| state_of(&w, n)), ["on_disk", "on_disk"]);
    let rows: i64 = w
        .db
        .read()
        .unwrap()
        .query_row("SELECT count(*) FROM media_file WHERE path = ?1 AND deleted_at IS NULL", [&imported.path], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(rows, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_in_the_download_go_beside_the_movie_and_leave_with_it() {
    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    file(&w.folder.join("heat.1080p-grp.mkv"), 900 * MB);
    file(&w.folder.join("heat.1080p-grp.en.srt"), 2048);
    file(&w.folder.join("heat.1080p-grp.srt"), 2048);
    file(&w.folder.join("Subs/2_French.srt"), 2048);
    file(&w.folder.join("heat.nfo"), 1024);

    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    let folder = w.data_dir.join("libraries/Movies/Heat (1995)");
    let mut files: Vec<String> =
        std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(
        files,
        [
            "Heat (1995) Bluray-1080p.2french.srt",
            "Heat (1995) Bluray-1080p.en.srt",
            "Heat (1995) Bluray-1080p.mkv",
            "Heat (1995) Bluray-1080p.srt"
        ]
    );
    // The catalogue knows which subtitle files belong to the video.
    let video = w.data_dir.join("libraries/Movies").join(&imported.path);
    assert_eq!(ar_catalog::subtitle_siblings(&video).len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_album_goes_into_the_artist_folder_with_its_tracks_and_cover() {
    let w = world("Heat", "Daft.Punk-Discovery-CD-FLAC-2001-GRP");
    let music = w.catalog.create_library("Music", "music", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'artist', name = 'Daft Punk', year = 1993, library_id = ?1 WHERE id = 1",
            [music],
        )
        .unwrap();
        conn.execute(
            "UPDATE item SET kind = 'album', name = 'Discovery', air_date = '2001-03-12', external_id = 'rg-1' WHERE id = 1",
            [],
        )
        .unwrap();
    }
    for track in ["01-daft_punk-one_more_time.flac", "02-daft_punk-aerodynamic.flac"] {
        file(&w.folder.join("Daft.Punk-Discovery-CD-FLAC-2001-GRP").join(track), 30 * MB);
    }
    file(&w.folder.join("Daft.Punk-Discovery-CD-FLAC-2001-GRP/cover.jpg"), 1024);
    file(&w.folder.join("Daft.Punk-Discovery-CD-FLAC-2001-GRP/00-daft_punk-discovery.nfo"), 1024);

    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Daft Punk/Discovery (2001)");
    assert_eq!((imported.size_bytes, imported.quality.as_deref()), (60 * MB, Some("FLAC")));
    let album = w.data_dir.join("libraries/Music/Daft Punk/Discovery (2001)");
    let mut files: Vec<String> =
        std::fs::read_dir(&album).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(files, ["01-daft_punk-one_more_time.flac", "02-daft_punk-aerodynamic.flac", "cover.jpg"]);
    assert_eq!(w.lifecycle.item_state(1).unwrap(), ItemState::OnDisk);
    // Each track is a file of the album.
    assert_eq!(w.catalog.title(1).unwrap().files.len(), 2);
    assert!(!w.folder.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_album_with_tracks_missing_is_refused() {
    // The album has 14 tracks at MusicBrainz; the download brings two.
    MUSICBRAINZ.with(|address| *address.borrow_mut() = Some(musicbrainz_with(14)));
    let w = world("Heat", "Daft.Punk-Discovery-CD-FLAC-2001-GRP");
    MUSICBRAINZ.with(|address| *address.borrow_mut() = None);
    let music = w.catalog.create_library("Music", "music", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute("UPDATE title SET kind = 'artist', name = 'Daft Punk', library_id = ?1 WHERE id = 1", [music])
            .unwrap();
        conn.execute("UPDATE item SET kind = 'album', name = 'Discovery', air_date = '2001-03-12', external_id = 'rg-1' WHERE id = 1", [])
            .unwrap();
    }
    let release = w.folder.join("Daft.Punk-Discovery-CD-FLAC-2001-GRP");
    for track in ["01-one_more_time.flac", "02-aerodynamic.flac"] {
        file(&release.join(track), 30 * MB);
    }
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(error.to_string().contains("2 sound files and the album has at least 14 tracks"), "{error}");

    // One long file with a cue sheet is a whole album and is taken.
    std::fs::remove_file(release.join("02-aerodynamic.flac")).unwrap();
    file(&release.join("01-one_more_time.cue"), 1024);
    assert!(w.importer.import_download(w.download, &w.folder).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_album_of_two_discs_keeps_every_track() {
    let w = world("Heat", "Daft.Punk-Alive-2CD-FLAC-2007-GRP");
    let music = w.catalog.create_library("Music", "music", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute("UPDATE title SET kind = 'artist', name = 'Daft Punk', library_id = ?1 WHERE id = 1", [music])
            .unwrap();
        conn.execute("UPDATE item SET kind = 'album', name = 'Alive', air_date = '2007-11-19' WHERE id = 1", [])
            .unwrap();
    }
    let release = w.folder.join("Daft.Punk-Alive-2CD-FLAC-2007-GRP");
    for disc in ["CD1", "CD2"] {
        for track in ["01.flac", "02.flac"] {
            file(&release.join(disc).join(track), 30 * MB);
        }
    }
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.size_bytes, 120 * MB);
    let album = w.data_dir.join("libraries/Music/Daft Punk/Alive (2007)");
    for kept in ["CD1/01.flac", "CD1/02.flac", "CD2/01.flac", "CD2/02.flac"] {
        assert!(album.join(kept).is_file(), "{kept} is missing");
    }
    assert_eq!(w.catalog.title(1).unwrap().files.len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anime_batch_is_split_by_the_number_from_the_first_episode() {
    let w = world("Heat", "[Group] Frieren - 01-04 [BD 1080p]");
    let library = w.catalog.create_library("Anime", "anime", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'series', name = 'Frieren', year = 2023, library_id = ?1 WHERE id = 1",
            [library],
        )
        .unwrap();
        // Season 1 has two episodes and season 2 goes on: its first episode is the third of the series.
        conn.execute(
            "UPDATE item SET kind = 'episode', season_number = 1, episode_number = 1, absolute_number = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        for (season, episode, absolute) in [(1, 2, 2), (2, 1, 3), (2, 2, 4)] {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, absolute_number, state, state_changed_at)
                 VALUES (1, 'episode', ?1, ?2, ?3, 'not_on_disk', ?4)",
                params![season, episode, absolute, now()],
            )
            .unwrap();
        }
    }
    for number in 1..=4 {
        file(&w.folder.join(format!("[Group] Frieren - 0{number} [BD 1080p][ABCD000{number}].mkv")), 40 * MB);
    }
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert!(imported.path.starts_with("Frieren (2023)/Season 01/Frieren (2023) - S01E01"), "{}", imported.path);
    let files = |season: &str| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(w.data_dir.join("libraries/Anime/Frieren (2023)").join(season))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    // The third and fourth files of the batch are the first two episodes of season 2.
    assert_eq!(files("Season 01").len(), 2);
    assert!(files("Season 02")[0].contains("S02E01") && files("Season 02")[1].contains("S02E02"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_identified_by_its_content_is_put_on_its_episode() {
    let w = world("Heat", "x");
    let library = make_series(&w);
    w.db.write().execute("INSERT INTO external_id (title_id, source, value) VALUES (1, 'tvdb', '777')", []).unwrap();
    let root = w.data_dir.join("libraries/Shows");
    file(&root.join("odd/[grp] 0123ABCD.mkv"), 40 * MB);
    file(&root.join("odd/another.mkv"), 40 * MB);

    // The series is found by its TVDB id, the episode by season and number.
    let title = w
        .importer
        .place_identified(library, "odd/[grp] 0123ABCD.mkv", None, Some("777"), &[], Some(1), 3)
        .await
        .unwrap();
    assert_eq!(title, 1);
    assert_eq!(state_of(&w, 3), "on_disk");
    // Counted from the first episode, number 2 is the second episode of the series.
    w.importer.place_identified(library, "odd/another.mkv", Some(1), None, &[], None, 2).await.unwrap();
    assert_eq!(state_of(&w, 2), "on_disk");
    // An episode the series does not have is refused with words a person can act on.
    let miss = w.importer.place_identified(library, "odd/another.mkv", Some(1), None, &[], Some(1), 40).await;
    assert!(miss.unwrap_err().contains("no season 1 episode 40"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_look_through_a_music_library_finds_albums_that_are_there() {
    let w = world("Heat", "x");
    let music = w.catalog.create_library("Music", "music", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, added_at) VALUES ('artist', ?1, 'Daft Punk', 'daft punk', ?2)",
            params![music, now()],
        )
        .unwrap();
        let artist = conn.last_insert_rowid();
        for (name, id) in [("Discovery", "rg-1"), ("Homework", "rg-2")] {
            conn.execute(
                "INSERT INTO item (title_id, kind, name, air_date, state_changed_at, external_id)
                 VALUES (?1, 'album', ?2, '2001-03-12', ?3, ?4)",
                params![artist, name, now(), id],
            )
            .unwrap();
        }
    }
    let root = w.data_dir.join("libraries/Music");
    file(&root.join("Daft Punk/Discovery (2001) [FLAC]/01 - One More Time.flac"), MB);
    file(&root.join("Daft Punk/Discovery (2001) [FLAC]/02 - Aerodynamic.flac"), MB);
    file(&root.join("Daft Punk/Discovery (2001) [FLAC]/cover.jpg"), MB);
    file(&root.join("Daft Punk/Unknown Album/01 - Song.mp3"), MB);
    file(&root.join("loose.mp3"), MB);

    let report = w.importer.scan_library(music).await.unwrap();
    assert_eq!((report.files, report.added, report.known), (4, 2, 0));
    let state = |name: &str| -> String {
        w.db.read().unwrap().query_row("SELECT state FROM item WHERE name = ?1", [name], |r| r.get(0)).unwrap()
    };
    assert_eq!(state("Discovery"), "on_disk");
    assert_eq!(state("Homework"), "not_on_disk");
    let why: Vec<&str> = report.unmatched.iter().map(|(_, reason)| reason.as_str()).collect();
    assert!(why.iter().any(|reason| reason.contains("no album “Unknown Album”")), "{why:?}");
    assert!(why.iter().any(|reason| reason.contains("not in an artist folder")), "{why:?}");
    // A second look knows the files.
    let again = w.importer.scan_library(music).await.unwrap();
    assert_eq!((again.added, again.known), (0, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_video_is_converted_as_its_library_asks() {
    // The test needs the real ffmpeg; without it there is nothing to check.
    let have = |tool: &str| std::process::Command::new(tool).arg("-version").output().is_ok_and(|o| o.status.success());
    if !have("ffmpeg") || !have("ffprobe") {
        eprintln!("ffmpeg is not installed; the conversion test is skipped");
        return;
    }
    let w = world("Heat", "x");
    let library: i64 = w.db.read().unwrap().query_row("SELECT id FROM library LIMIT 1", [], |r| r.get(0)).unwrap();
    let name: String =
        w.db.read().unwrap().query_row("SELECT folder FROM library WHERE id = ?1", [library], |r| r.get(0)).unwrap();
    let root = w.data_dir.join("libraries").join(&name);
    std::fs::create_dir_all(root.join("Heat (1995)")).unwrap();
    // Two seconds of a test picture with a tone: H.264 at 1280x720 with MP3 sound, in an MKV file.
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=1280x720:rate=10",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "libmp3lame",
            "-shortest",
        ])
        .arg(root.join("Heat (1995)/Heat (1995).mkv"))
        .status()
        .unwrap();
    assert!(made.success());

    // Files that are there when conversion is turned on stay as they are.
    let add = |path: &str| {
        w.db.write()
            .execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (1, ?1, ?2, 1, ?3)",
                params![library, path, now()],
            )
            .unwrap();
    };
    add("Heat (1995)/Heat (1995).mkv");
    let convert = ar_catalog::Conversion {
        video: "h265".into(),
        max_height: 480,
        audio: "aac".into(),
        container: "mp4".into(),
        quality: "small".into(),
    };
    w.catalog.set_conversion(library, Some(&convert)).unwrap();
    assert!(w.importer.items_to_convert(10).unwrap().is_empty());

    // A file that comes in afterwards is converted.
    w.db.write().execute("UPDATE media_file SET converted_at = NULL", []).unwrap();
    assert_eq!(w.importer.items_to_convert(10).unwrap(), vec![1]);
    let outcome = w.importer.convert_item(1).await.unwrap();
    assert!(outcome.starts_with("converted"), "{outcome}");
    let (path, info): (String, String) =
        w.db.read()
            .unwrap()
            .query_row("SELECT path, media_info FROM media_file WHERE item_id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
    assert_eq!(path, "Heat (1995)/Heat (1995).mp4");
    assert!(root.join(&path).is_file());
    assert!(!root.join("Heat (1995)/Heat (1995).mkv").exists());
    let info: serde_json::Value = serde_json::from_str(&info).unwrap();
    assert_eq!(
        (info["videoCodec"].as_str(), info["height"].as_i64(), info["audioCodec"].as_str()),
        (Some("hevc"), Some(480), Some("aac"))
    );
    // A second look finds nothing to do.
    assert!(w.importer.items_to_convert(10).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_for_an_item_no_longer_wanted_is_not_the_releases_fault() {
    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    file(&w.folder.join("Heat.1995.1080p.BluRay.x264-GRP.mkv"), 900 * MB);
    // The request went while it downloaded.
    w.lifecycle.transition(1, ItemState::NotOnDisk, None).unwrap();
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(matches!(error, ImportError::NotWanted), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_season_pack_replaces_a_file_of_lower_quality_and_leaves_a_better_one() {
    let w = world("Heat", "Dark.S01.1080p.WEB.H264-GRP");
    let library = make_series(&w);
    w.db.write()
        .execute(
            "UPDATE quality_profile SET qualities = '[\"Bluray-1080p\",\"WEB-1080p\",\"HDTV-720p\"]' WHERE id = 1",
            [],
        )
        .unwrap();
    let season = w.data_dir.join("libraries/Shows/Dark (2017)/Season 01");
    // Episode 4 is on disk in a worse quality, episode 6 in a better one.
    {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at)
             VALUES (1, 'episode', 1, 6, 'on_disk', ?1)",
            [now()],
        )
        .unwrap();
        for (number, quality) in [(4, "HDTV-720p"), (6, "Bluray-1080p")] {
            let path = format!("Dark (2017)/Season 01/old e{number}.mkv");
            conn.execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at)
                 SELECT id, ?1, ?2, 1, ?3, ?4 FROM item WHERE title_id = 1 AND episode_number = ?5",
                params![library, path, quality, now(), number],
            )
            .unwrap();
        }
    }
    file(&season.join("old e4.mkv"), 40 * MB);
    file(&season.join("old e6.mkv"), 40 * MB);
    for number in 1..=6 {
        file(&w.folder.join(format!("Dark.S01.1080p.WEB.H264-GRP/dark.s01e0{number}.1080p.web.h264-grp.mkv")), 40 * MB);
    }

    w.importer.import_download(w.download, &w.folder).await.unwrap();
    let quality = |number: i64| -> String {
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT f.quality FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE i.title_id = 1 AND i.episode_number = ?1 AND f.deleted_at IS NULL",
                [number],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(quality(4), "WEB-1080p", "the worse file was replaced");
    assert!(!season.join("old e4.mkv").exists());
    assert_eq!(quality(6), "Bluray-1080p", "the better file stays");
    assert!(season.join("old e6.mkv").exists());
    assert_eq!([4, 6].map(|n| state_of(&w, n)), ["on_disk", "on_disk"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anime_pack_is_matched_in_the_numbering_releases_use() {
    let w = world("Heat", "Made.Up.Anime.S02.1080p.WEB.H264-GRP");
    let library = w.catalog.create_library("Anime", "series", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'series', name = 'Made Up Anime', year = 2016, library_id = ?1 WHERE id = 1",
            [library],
        )
        .unwrap();
        // TMDB counts one long season: its S01E26 to S01E28 are what releases call S02E01 to S02E03.
        conn.execute(
            "UPDATE item SET kind = 'episode', season_number = 1, episode_number = 26, alt_season = 2, alt_episode = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        for (number, alt) in [(25, (1, 25)), (27, (2, 2)), (28, (2, 3))] {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, alt_season, alt_episode, state, state_changed_at)
                 VALUES (1, 'episode', 1, ?1, ?2, ?3, 'wanted', ?4)",
                params![number, alt.0, alt.1, now()],
            )
            .unwrap();
        }
    }
    for number in 1..=3 {
        file(&w.folder.join(format!("Made.Up.Anime.S02E0{number}.1080p.WEB.H264-GRP.mkv")), 40 * MB);
    }
    w.importer.import_download(w.download, &w.folder).await.unwrap();
    let path = |tmdb_episode: i64| -> Option<String> {
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT f.path FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE i.title_id = 1 AND i.episode_number = ?1 AND f.deleted_at IS NULL",
                [tmdb_episode],
                |r| r.get(0),
            )
            .ok()
    };
    // Release S02E03 is TMDB S01E28; the last episode of release season 1 is not in the pack.
    assert!(path(28).is_some_and(|p| p.contains("S01E28")), "{:?}", path(28));
    assert!(path(26).is_some() && path(27).is_some());
    assert_eq!(path(25), None);
}

/// "Made Up Number" as TMDB counts it: one season of 24. Releases count 13 to 24 as season 2; 1 to 12 are the same
/// in both, so they have no other number. The download is for episode `own`; `rest` is how the others stand.
fn half_renumbered(release: &str, own: i64, rest: &str) -> World {
    let w = world("Heat", release);
    let library = w.catalog.create_library("Anime", "anime", "keep", 1).unwrap().id;
    let conn = w.db.write();
    conn.execute(
        "UPDATE title SET kind = 'series', name = 'Made Up Number', year = 2016, library_id = ?1 WHERE id = 1",
        [library],
    )
    .unwrap();
    let alt = |number: i64| (number > 12).then_some((2, number - 12));
    conn.execute(
        "UPDATE item SET kind = 'episode', season_number = 1, episode_number = ?1, absolute_number = ?1,
                alt_season = ?2, alt_episode = ?3 WHERE id = 1",
        params![own, alt(own).map(|a| a.0), alt(own).map(|a| a.1)],
    )
    .unwrap();
    for number in (1..=24).filter(|n| *n != own) {
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, absolute_number, alt_season, alt_episode,
                               state, state_changed_at)
             VALUES (1, 'episode', 1, ?1, ?1, ?2, ?3, ?4, ?5)",
            params![number, alt(number).map(|a| a.0), alt(number).map(|a| a.1), rest, now()],
        )
        .unwrap();
    }
    drop(conn);
    w
}

fn on_disk(w: &World) -> Vec<i64> {
    let conn = w.db.read().unwrap();
    let mut stmt =
        conn.prepare("SELECT episode_number FROM item WHERE title_id = 1 AND state = 'on_disk' ORDER BY 1").unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn episodes_without_another_number_count_with_their_own_beside_later_seasons_that_have_one() {
    let w = half_renumbered("[Group] Made Up Number (S1) [BD][1080p][x265]", 1, "wanted");
    for number in 1..=12 {
        file(&w.folder.join(format!("Season 1/Made Up Number - S01E{number:02} - Name.mkv")), 40 * MB);
    }
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert!(imported.path.contains("S01E01"), "{}", imported.path);
    assert_eq!(on_disk(&w), (1..=12).collect::<Vec<_>>());

    // The season that is numbered otherwise is matched as before, and its episode 1 is not the first one.
    let w = half_renumbered("[Group] Made Up Number (S2) [BD][1080p][x265]", 13, "wanted");
    for number in 1..=12 {
        file(&w.folder.join(format!("Season 2/Made Up Number - S02E{number:02} - Name.mkv")), 40 * MB);
    }
    w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(on_disk(&w), (13..=24).collect::<Vec<_>>());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_own_number_that_releases_give_to_another_episode_does_not_count() {
    // Releases call TMDB's S01E24 S03E01, and TMDB has an S03E01 of its own that they do not number.
    let w = half_renumbered("[Group] Made Up Number (S3) [BD][1080p][x265]", 24, "wanted");
    {
        let conn = w.db.write();
        conn.execute("UPDATE item SET alt_season = 3, alt_episode = 1 WHERE episode_number = 24", []).unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at)
             VALUES (1, 'episode', 3, 1, 'wanted', ?1)",
            [now()],
        )
        .unwrap();
    }
    file(&w.folder.join("Made Up Number - S03E01 - Name.mkv"), 40 * MB);
    w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(on_disk(&w), [24]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_named_with_its_season_after_it_is_imported_as_that_episode() {
    let name = "[Moe-Raws] Made Up Show #05 S01 (AT-X 1920x1080 x264 AAC)";
    let w = world("Heat", name);
    make_series(&w);
    w.db.write().execute("UPDATE title SET name = 'Made Up Show' WHERE id = 1", []).unwrap();
    w.db.write().execute("UPDATE item SET episode_number = 9 WHERE title_id = 1 AND episode_number = 5", []).unwrap();
    w.db.write().execute("UPDATE item SET episode_number = 5, name = NULL WHERE id = 1", []).unwrap();
    file(&w.folder.join(format!("{name}.mkv")), 40 * MB);
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Made Up Show (2017)/Season 01/Made Up Show (2017) - S01E05 HDTV-1080p.mkv");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_that_holds_one_video_is_imported_as_its_episode() {
    let w = world("Heat", "Dark.S01.1080p.WEB.H264-GRP");
    make_series(&w);
    // One video, and its name says no episode.
    file(&w.folder.join("Dark.S01.1080p.WEB.H264-GRP/video.mkv"), 40 * MB);
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, "Dark (2017)/Season 01/Dark (2017) - S01E01 - Secrets WEB-1080p.mkv");
    // The other episodes got nothing from it.
    assert_eq!([2, 3].map(|n| state_of(&w, n)), ["wanted", "not_on_disk"]);
}

/// A made-up file-facts reader: the picture size comes from the file's name ("w1280h720").
fn reader_by_name() -> ar_import::facts::ReadFacts {
    std::sync::Arc::new(|path: PathBuf| {
        Box::pin(async move {
            let name = path.file_name()?.to_string_lossy().into_owned();
            let size = name.split('w').nth(1)?.split('.').next()?.to_string();
            let (width, height) = size.split_once('h')?;
            Some(ar_import::facts::FileFacts {
                width: width.parse().ok(),
                height: height.parse().ok(),
                ..Default::default()
            })
        })
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_unknown_quality_is_read_and_replaced_by_a_pack_only_when_that_is_better() {
    let w = world("Heat", "Dark.S01.1080p.WEB.H264-GRP");
    let library = make_series(&w);
    w.db.write()
        .execute("UPDATE quality_profile SET qualities = '[\"Bluray-1080p\",\"WEB-1080p\",\"HDTV-1080p\",\"HDTV-720p\"]' WHERE id = 1", [])
        .unwrap();
    let season = w.data_dir.join("libraries/Shows/Dark (2017)/Season 01");
    // Episodes 4 and 6 are on disk with no quality recorded; 7 cannot be read at all.
    {
        let conn = w.db.write();
        for number in [6, 7] {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at)
                 VALUES (1, 'episode', 1, ?1, 'on_disk', ?2)",
                params![number, now()],
            )
            .unwrap();
        }
        for (number, path, release) in [
            (4, "Dark (2017)/Season 01/old e4 w1280h720.mkv", None),
            (6, "Dark (2017)/Season 01/old e6 w1920h1080.mkv", Some("Dark.S01E06.1080p.BluRay.x264-OLD")),
            (7, "Dark (2017)/Season 01/old e7.mkv", None),
        ] {
            conn.execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, added_at)
                 SELECT id, ?1, ?2, 1, NULL, ?3, ?4 FROM item WHERE title_id = 1 AND episode_number = ?5",
                params![library, path, release, now(), number],
            )
            .unwrap();
        }
    }
    for old in ["old e4 w1280h720.mkv", "old e6 w1920h1080.mkv", "old e7.mkv"] {
        file(&season.join(old), 40 * MB);
    }
    for number in 1..=7 {
        file(&w.folder.join(format!("Dark.S01.1080p.WEB.H264-GRP/dark.s01e0{number}.1080p.web.h264-grp.mkv")), 40 * MB);
    }
    let importer = w.importer.clone().with_facts_reader(reader_by_name());
    importer.import_download(w.download, &w.folder).await.unwrap();

    let file_of = |number: i64| -> (Option<String>, String) {
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT f.quality, f.path FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE i.title_id = 1 AND i.episode_number = ?1 AND f.deleted_at IS NULL",
                [number],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    // 720p with no source said: HDTV-720p, below the pack's WEB-1080p, so replaced.
    assert_eq!(file_of(4).0.as_deref(), Some("WEB-1080p"));
    assert!(!season.join("old e4 w1280h720.mkv").exists());
    // 1080p from a BluRay release: Bluray-1080p, better than the pack, so kept.
    assert_eq!(file_of(6), (Some("Bluray-1080p".into()), "Dark (2017)/Season 01/old e6 w1920h1080.mkv".into()));
    // Unreadable: no quality, left alone, and not read again.
    assert_eq!(file_of(7), (None, "Dark (2017)/Season 01/old e7.mkv".into()));
    let checked: Option<i64> =
        w.db.read()
            .unwrap()
            .query_row("SELECT quality_checked_at FROM media_file WHERE path LIKE '%old e7.mkv'", [], |r| r.get(0))
            .unwrap();
    assert!(checked.is_some());
    // An episode watched and deleted is not brought back by the pack (William, 2026-12-11).
    assert_eq!(state_of(&w, 5), "deleted");
    let deleted_files: i64 =
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM media_file f JOIN item i ON i.id = f.item_id
              WHERE i.title_id = 1 AND i.episode_number = 5 AND f.deleted_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(deleted_files, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_named_after_a_later_season_goes_to_that_season() {
    let w = world("Heat", "[Group] Made Up Show II S01 (BD 1080p)");
    let library = w.catalog.create_library("Anime", "anime", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'series', name = 'Made Up Show', year = 2015, library_id = ?1 WHERE id = 1",
            [library],
        )
        .unwrap();
        conn.execute("INSERT INTO title_alias (title_id, name) VALUES (1, 'Made Up Show II')", []).unwrap();
        // The download is for season 2 episode 1; season 1 episodes 1 and 2 are wanted too.
        conn.execute(
            "UPDATE item SET kind = 'episode', season_number = 2, episode_number = 1, absolute_number = 3 WHERE id = 1",
            [],
        )
        .unwrap();
        for (season, episode, absolute) in [(2, 2, 4), (1, 1, 1), (1, 2, 2)] {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, absolute_number, state, state_changed_at)
                 VALUES (1, 'episode', ?1, ?2, ?3, 'wanted', ?4)",
                params![season, episode, absolute, now()],
            )
            .unwrap();
        }
    }
    for number in 1..=2 {
        file(&w.folder.join(format!("[Group] Made Up Show II - 0{number} (BD 1080p).mkv")), 40 * MB);
    }
    w.importer.import_download(w.download, &w.folder).await.unwrap();
    let state = |season: i64, episode: i64| -> String {
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT state FROM item WHERE title_id = 1 AND season_number = ?1 AND episode_number = ?2",
                [season, episode],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!([state(2, 1), state(2, 2), state(1, 1), state(1, 2)], ["on_disk", "on_disk", "wanted", "wanted"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_with_an_episode_name_too_long_for_a_file_name_puts_every_episode() {
    let w = world("Heat", "Dark.S01.1080p.WEB.H264-GRP");
    make_series(&w);
    // Episode 2 has a name of 300 letters, some of them two bytes long: far over the 255 bytes a
    // file system allows in one name.
    let long = "Ein sehr langer Titel über alles, ".repeat(9);
    w.db.write().execute("UPDATE item SET name = ?1 WHERE title_id = 1 AND episode_number = 2", [&long]).unwrap();
    for number in 1..=3 {
        file(&w.folder.join(format!("Dark.S01.1080p.WEB.H264-GRP/dark.s01e0{number}.1080p.web.h264-grp.mkv")), 40 * MB);
    }
    w.importer.import_download(w.download, &w.folder).await.unwrap();
    let season = w.data_dir.join("libraries/Shows/Dark (2017)/Season 01");
    let mut files: Vec<String> =
        std::fs::read_dir(&season).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(files[1].starts_with("Dark (2017) - S01E02 - Ein sehr langer Titel über alles"), "{}", files[1]);
    assert!(files[1].ends_with(" WEB-1080p.mkv") && files[1].len() <= ar_import::MAX_NAME_BYTES, "{}", files[1]);
    assert_eq!([1, 2, 3].map(|n| state_of(&w, n)), ["on_disk", "on_disk", "on_disk"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_left_importing_with_no_import_job_gets_one_at_start() {
    let w = world("Heat", "Heat.1995.1080p.BluRay.x264-GRP");
    // Its import failed for good under an older version: the job is failed, the download importing.
    w.db.write()
        .execute(
            "INSERT INTO job (kind, payload, state, priority, run_at, created_at, attempts)
             VALUES ('import_download', ?1, 'failed', 15, 0, 0, 3)",
            [format!(r#"{{"downloadId":{}}}"#, w.download)],
        )
        .unwrap();
    // Another download waits with its import job still queued: it is left alone.
    let other = {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO download (item_id, protocol, name, state, folder, created_at) VALUES (1, 'usenet', 'Heat.1995.720p.WEB-X', 'importing', '2-y', 0)",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    w.jobs.enqueue(ar_import::JOB_IMPORT, serde_json::json!({"downloadId": other}), 15).unwrap();

    assert_eq!(ar_import::requeue_stranded_imports(&w.db, &w.jobs).unwrap(), vec![w.download]);
    // Once queued, it is not queued twice.
    assert!(ar_import::requeue_stranded_imports(&w.db, &w.jobs).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_that_cannot_be_read_is_not_imported() {
    // The movie itself: the download is refused, and nothing reaches the library.
    let w = world("Made Up Movie", "Made.Up.Movie.2004.MULTi.1080p.BluRay.x264-GRP");
    file(&w.folder.join("Made.Up.Movie.2004.MULTi.1080p.BluRay.x264-GRP/broken.mkv"), 900 * MB);
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(
        matches!(&error, ImportError::Unusable(why) if why.starts_with(ar_import::VIDEO_UNREADABLE)
            && why.contains("Invalid data found when processing input")),
        "{error}"
    );
    assert!(!w.data_dir.join("libraries/Movies/Made Up Movie (1995)").exists());
    assert_eq!(w.lifecycle.item_state(1).unwrap(), ItemState::Downloading);

    // Another episode's file in a pack: that episode is left out, the rest go in.
    let w = world("Heat", "Dark.S01.1080p.WEB.H264-GRP");
    make_series(&w);
    file(&w.folder.join("dark.s01e01.1080p.mkv"), 40 * MB);
    file(&w.folder.join("dark.s01e02.1080p.broken.mkv"), 40 * MB);
    file(&w.folder.join("dark.s01e03.1080p.mkv"), 40 * MB);
    w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!([1, 2, 3].map(|n| state_of(&w, n)), ["on_disk", "wanted", "on_disk"]);
}

/// With the real ffprobe: a clip reads; the same clip with its first bytes zeroed, as when its
/// first articles never arrived, and random bytes do not.
#[tokio::test(flavor = "multi_thread")]
async fn ffprobe_tells_a_video_from_a_broken_file() {
    let have = |tool: &str| std::process::Command::new(tool).arg("-version").output().is_ok_and(|o| o.status.success());
    if !have("ffmpeg") || !have("ffprobe") {
        eprintln!("ffmpeg is not installed; skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("ar-import-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("clip.mkv");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25:duration=2"])
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(made.success());
    let check = ar_import::facts::ffprobe_check();
    assert_eq!(check(clip.clone()).await, ar_import::facts::VideoCheck::Readable);

    let mut bytes = std::fs::read(&clip).unwrap();
    bytes[..4].copy_from_slice(&[0, 0, 0, 0]);
    let zeroed = dir.join("zeroed.mkv");
    std::fs::write(&zeroed, &bytes).unwrap();
    assert!(matches!(check(zeroed).await, ar_import::facts::VideoCheck::Unreadable(_)));

    // Random bytes, made from a simple sequence so the test needs nothing more.
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let random: Vec<u8> = (0..2_000_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect();
    let noise = dir.join("noise.mkv");
    std::fs::write(&noise, random).unwrap();
    let outcome = check(noise).await;
    assert!(matches!(outcome, ar_import::facts::VideoCheck::Unreadable(_)), "{outcome:?}");

    // No ffprobe at all: nothing is known, and nothing is refused for it.
    let missing = ar_import::facts::check_with(Path::new("/nonexistent/ffprobe"), &clip).await;
    assert!(matches!(missing, ar_import::facts::VideoCheck::CannotCheck(_)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An anime library with "Made Up Show", known also as "Made Up Show II" for its second season,
/// two seasons of 13 episodes, and a download for season `season` episode 13 from `release`,
/// whose folder holds the second season's 13 files.
fn second_season_batch(release: &str, season: i64) -> World {
    let w = world("Heat", release);
    let library = w.catalog.create_library("Anime", "anime", "keep", 1).unwrap().id;
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'series', name = 'Made Up Show', year = 2015, library_id = ?1 WHERE id = 1",
            [library],
        )
        .unwrap();
        conn.execute("INSERT INTO title_alias (title_id, name) VALUES (1, 'Made Up Show II')", []).unwrap();
        conn.execute(
            "UPDATE item SET kind = 'episode', season_number = ?1, episode_number = 13, absolute_number = ?2 WHERE id = 1",
            params![season, (season - 1) * 13 + 13],
        )
        .unwrap();
        for s in 1..=2 {
            for e in 1..=13 {
                if (s, e) == (season, 13) {
                    continue;
                }
                conn.execute(
                    "INSERT INTO item (title_id, kind, season_number, episode_number, absolute_number, state, state_changed_at)
                     VALUES (1, 'episode', ?1, ?2, ?3, 'on_disk', ?4)",
                    params![s, e, (s - 1) * 13 + e, now()],
                )
                .unwrap();
            }
        }
    }
    for number in 1..=13 {
        file(&w.folder.join(format!("Made Up Show II - {number:02} (BD 1080p).mkv")), 40 * MB);
    }
    w
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_of_a_later_season_is_not_put_on_the_first_seasons_episode() {
    // "1 - 13" is a batch of the second season: it has no file for season 1 episode 13.
    let release = "[Group] Made Up Show II 1 - 13 [Dual Audio 1080p 10bit x265 BD]";
    let w = second_season_batch(release, 1);
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(
        matches!(&error, ImportError::Unusable(why) if why == "The release holds no file for season 1 episode 13."),
        "{error}"
    );
    // For season 2 episode 13 it is the file numbered 13.
    let w = second_season_batch(release, 2);
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert!(imported.path.contains("S02E13"), "{}", imported.path);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_episode_from_a_folder_of_many_videos_is_the_one_its_name_says() {
    // Taken as one episode, the release holds 13 videos: none is season 1 episode 13.
    let w = second_season_batch("[Group] Made Up Show II - 13 (BD 1080p)", 1);
    let error = w.importer.import_download(w.download, &w.folder).await.unwrap_err();
    assert!(matches!(&error, ImportError::Unusable(why) if why.contains("season 1 episode 13")), "{error}");
    assert!(!w.data_dir.join("libraries/Anime/Made Up Show (2015)/Season 01").exists());
    // For season 2 episode 13, the file named 13 and not the largest.
    let w = second_season_batch("[Group] Made Up Show II - 13 (BD 1080p)", 2);
    file(&w.folder.join("Made Up Show II - 05 (BD 1080p).mkv"), 90 * MB);
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.size_bytes, 40 * MB);
    assert!(imported.path.contains("S02E13"), "{}", imported.path);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_episode_goes_in_the_folder_the_series_has_even_in_the_old_naming() {
    let w = world("Heat", "Beheneko.S01E02.1080p.WEB.H264-GRP");
    let shows = w.catalog.create_library("Shows", "anime", "keep", 1).unwrap().id;
    let old = "Beheneko- The Elf-Girl's Cat (2025)";
    {
        let conn = w.db.write();
        conn.execute(
            "UPDATE title SET kind = 'series', name = 'Beheneko: The Elf-Girl''s Cat', year = 2025, library_id = ?1 WHERE id = 1",
            [shows],
        )
        .unwrap();
        conn.execute("UPDATE item SET kind = 'episode', season_number = 1, episode_number = 2 WHERE id = 1", [])
            .unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at) VALUES (1, 'episode', 1, 1, 'on_disk', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at)
             VALUES (2, ?1, ?2, 1, 'WEB-1080p', 1)",
            params![shows, format!("{old}/Season 01/{old} - S01E01 WEB-1080p.mkv")],
        )
        .unwrap();
    }
    file(&w.folder.join("beheneko.s01e02.mkv"), 40 * MB);
    let imported = w.importer.import_download(w.download, &w.folder).await.unwrap();
    assert_eq!(imported.path, format!("{old}/Season 01/{old} - S01E02 WEB-1080p.mkv"));
}
