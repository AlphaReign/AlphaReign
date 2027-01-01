//! A program that unpacks and is ended by a signal loses no release. Alone in its process, as it sets the PATH.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;

use ar_usenet::Outcome;
use ar_usenet::fake::{FakeServer, nzb_document};

mod world;
use world::{data, world};

#[test]
fn a_download_whose_unpacking_was_ended_is_fetched_again() {
    let tools = std::env::temp_dir().join(format!("alphareign-unpackers-{}", std::process::id()));
    std::fs::create_dir_all(&tools).unwrap();
    let path = std::env::join_paths(
        std::iter::once(tools.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    );
    // SAFETY: this test is the only one in its process, and nothing else reads the environment now.
    unsafe { std::env::set_var("PATH", path.unwrap()) };
    let unpacker = |does: &str| {
        let program = tools.join("unrar");
        std::fs::write(&program, format!("#!/bin/sh\n{does}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // The last word is the folder to unpack into.
    let good = "for a do out=$a; done; head -c 300000 /dev/zero > \"$out/film.mkv\"";
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let post = || async {
            let mut fake = FakeServer::default();
            let archive = [&b"Rar!\x1a\x07\x01\x00"[..], &data(100_000, 1)].concat();
            let rar = fake.post("film.rar", &archive, 25_000);
            let (fake, news) = fake.start().await;
            (fake, world(nzb_document(&[&rar.nzb_entry], None), news).await)
        };
        for signal in ["KILL", "TERM", "SEGV"] {
            let (_fake, (w, id)) = post().await;
            unpacker(&format!("kill -{signal} $$"));
            for _ in 0..2 {
                let outcome = w.usenet.run(id).await.unwrap();
                assert!(matches!(outcome, Outcome::Waiting { .. }), "{signal}: {outcome:?}");
                assert_eq!(w.state(id).0, "queued", "{signal}");
            }
            unpacker(good);
            let outcome = w.usenet.run(id).await.unwrap();
            let Outcome::Ready { folder } = outcome else { panic!("{signal}: {outcome:?}") };
            assert!(folder.starts_with(&w.data_dir) && folder.join("film.mkv").is_file());
        }
        // Not without end; and then the release is not one that is lost for good.
        let (_fake, (w, id)) = post().await;
        unpacker("kill -KILL $$");
        for _ in 0..2 {
            assert!(matches!(w.usenet.run(id).await.unwrap(), Outcome::Waiting { .. }));
        }
        let outcome = w.usenet.run(id).await.unwrap();
        assert!(matches!(outcome, Outcome::Failed { lasting: false, .. }), "{outcome:?}");
        // One that says itself that the archive is broken is believed at once.
        let (_fake, (w, id)) = post().await;
        unpacker("echo it is broken; exit 3");
        let outcome = w.usenet.run(id).await.unwrap();
        assert!(matches!(outcome, Outcome::Failed { lasting: true, .. }), "{outcome:?}");
    });
    let _ = std::fs::remove_dir_all(tools);
}
