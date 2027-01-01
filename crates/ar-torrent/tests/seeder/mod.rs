//! Somebody on this machine who has a torrent, and a tracker that names them. The torrent is private, so that it
//! is looked for nowhere else.

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;

use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    AddTorrent, AddTorrentOptions, CreateTorrentOptions, ListenerOptions, ManagedTorrent, Session, SessionOptions,
    create_torrent,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A port nobody listens on. One made from the number of the process was taken now and then, when the tests ran several times at once.
/// The downloader needs the same one for TCP and for UDP. It is none of those the system gives to others by itself.
pub fn free_port() -> i64 {
    use std::hash::{BuildHasher, Hasher};
    loop {
        let any = std::collections::hash_map::RandomState::new().build_hasher().finish();
        let port = 20_000 + (any % 12_000) as u16;
        // Another run of the tests must not take it before it is used: each holds a second port as its mark, to its end.
        let Ok(mark) = std::net::TcpListener::bind(("127.0.0.1", port + 12_000)) else { continue };
        let tcp = std::net::TcpListener::bind(("0.0.0.0", port));
        let udp = std::net::UdpSocket::bind(("0.0.0.0", port));
        if tcp.is_ok() && udp.is_ok() {
            std::mem::forget(mark);
            return i64::from(port);
        }
    }
}

pub struct Seeder {
    pub torrent: Vec<u8>,
    handle: Arc<ManagedTorrent>,
    _session: Arc<Session>,
}

impl Seeder {
    pub async fn new(folder: &Path) -> Seeder {
        let options = SessionOptions {
            dht: None,
            disable_local_service_discovery: true,
            listen: Some(ListenerOptions { listen_addr: (Ipv4Addr::LOCALHOST, 0).into(), ..Default::default() }),
            ..Default::default()
        };
        let session = Session::new_with_opts(folder.to_path_buf(), options).await.unwrap();
        let port = session.listen_addr().unwrap().port();

        let tracker = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/announce", tracker.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut peer, _)) = tracker.accept().await {
                let mut asked = [0u8; 4096];
                let _ = peer.read(&mut asked).await;
                let mut body = b"d8:intervali60e5:peers6:".to_vec();
                body.extend([127, 0, 0, 1]);
                body.extend(port.to_be_bytes());
                body.push(b'e');
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = peer.write_all(&[head.as_bytes(), &body].concat()).await;
            }
        });

        let options =
            CreateTorrentOptions { trackers: vec![url], piece_length: Some(1024 * 1024), ..Default::default() };
        let made = create_torrent(folder, options, &BlockingSpawner::new(1)).await.unwrap();
        let mut torrent = made.as_bytes().unwrap().to_vec();
        // "private" comes right after the checksums, the last entry of the torrent's description.
        let start = torrent.windows(8).position(|part| part == b"6:pieces").unwrap() + 8;
        let colon = start + torrent[start..].iter().position(|byte| *byte == b':').unwrap();
        let length: usize = std::str::from_utf8(&torrent[start..colon]).unwrap().parse().unwrap();
        let end = colon + 1 + length;
        assert_eq!(torrent[end], b'e');
        torrent.splice(end..end, *b"7:privatei1e");

        let options = AddTorrentOptions {
            output_folder: Some(folder.to_string_lossy().into_owned()),
            overwrite: true,
            disable_trackers: true,
            ..Default::default()
        };
        let added = session.add_torrent(AddTorrent::from_bytes(torrent.clone()), Some(options)).await.unwrap();
        let handle = added.into_handle().unwrap();
        handle.wait_until_completed().await.unwrap();
        Seeder { torrent, handle, _session: session }
    }

    /// The bytes that were fetched from it so far.
    pub fn given(&self) -> u64 {
        self.handle.stats().uploaded_bytes
    }
}
