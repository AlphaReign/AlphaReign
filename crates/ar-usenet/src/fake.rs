//! A small news server that serves articles from memory. For tests and local development.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use crate::yenc;

#[derive(Default)]
pub struct FakeServer {
    /// Article bodies by message id.
    pub articles: HashMap<String, Vec<u8>>,
    /// Required sign-in, if any.
    pub login: Option<(String, String)>,
    pub bodies_served: AtomicUsize,
    pub connections_opened: AtomicUsize,
    /// A wait before each article, so a test can stop a download halfway.
    pub body_delay: std::time::Duration,
}

/// One file of a post: its name, its bytes, and the NZB `<file>` element that describes it.
pub struct Posted {
    pub name: String,
    pub data: Vec<u8>,
    pub nzb_entry: String,
    pub message_ids: Vec<String>,
}

impl FakeServer {
    /// Split `data` into articles of `part_size` bytes, store them, and return the NZB entry.
    pub fn post(&mut self, name: &str, data: &[u8], part_size: usize) -> Posted {
        let parts: Vec<&[u8]> = if data.is_empty() { vec![data] } else { data.chunks(part_size).collect() };
        let total = parts.len() as u32;
        let mut segments = String::new();
        let mut message_ids = Vec::new();
        let mut offset = 0u64;
        for (index, part) in parts.iter().enumerate() {
            let number = index as u32 + 1;
            let message_id = format!("{name}.{number}@fake.alphareign");
            let body = yenc::encode(name, data.len() as u64, number, total, offset, part);
            segments.push_str(&format!("<segment bytes=\"{}\" number=\"{number}\">{message_id}</segment>", body.len()));
            self.articles.insert(message_id.clone(), body);
            message_ids.push(message_id);
            offset += part.len() as u64;
        }
        let nzb_entry = format!(
            "<file poster=\"fake\" date=\"1\" subject=\"[1/1] - &quot;{name}&quot; yEnc (1/{total})\">\
             <groups><group>alt.binaries.test</group></groups><segments>{segments}</segments></file>"
        );
        Posted { name: name.to_string(), data: data.to_vec(), nzb_entry, message_ids }
    }

    /// Start serving on a free local port.
    pub async fn start(self) -> (Arc<Self>, SocketAddr) {
        let server = Arc::new(self);
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.expect("bind a local port");
        let addr = listener.local_addr().expect("local address");
        let shared = server.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let server = shared.clone();
                tokio::spawn(async move {
                    let _ = server.serve(socket).await;
                });
            }
        });
        (server, addr)
    }

    async fn serve(&self, socket: tokio::net::TcpStream) -> std::io::Result<()> {
        self.connections_opened.fetch_add(1, Ordering::SeqCst);
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"200 fake news server ready\r\n").await?;
        let mut user: Option<String> = None;
        let mut signed_in = self.login.is_none();

        while let Some(line) = lines.next_line().await? {
            let (command, argument) = line.split_once(' ').unwrap_or((line.as_str(), ""));
            match command.to_ascii_uppercase().as_str() {
                "AUTHINFO" => {
                    let (kind, value) = argument.split_once(' ').unwrap_or((argument, ""));
                    if kind.eq_ignore_ascii_case("USER") {
                        user = Some(value.to_string());
                        write.write_all(b"381 password required\r\n").await?;
                    } else {
                        let ok = match &self.login {
                            Some((name, password)) => user.as_deref() == Some(name) && value == password,
                            None => true,
                        };
                        signed_in = ok;
                        write
                            .write_all(if ok { b"281 welcome\r\n" } else { b"481 wrong user name or password\r\n" })
                            .await?;
                    }
                }
                "BODY" if !signed_in => write.write_all(b"480 sign in first\r\n").await?,
                "BODY" => {
                    if !self.body_delay.is_zero() {
                        tokio::time::sleep(self.body_delay).await;
                    }
                    let id = argument.trim().trim_matches(|c| c == '<' || c == '>');
                    match self.articles.get(id) {
                        Some(body) => {
                            self.bodies_served.fetch_add(1, Ordering::SeqCst);
                            let mut out = format!("222 0 <{id}>\r\n").into_bytes();
                            for line in body.split_inclusive(|b| *b == b'\n') {
                                if line.starts_with(b".") {
                                    out.push(b'.');
                                }
                                out.extend_from_slice(line);
                            }
                            out.extend_from_slice(b".\r\n");
                            write.write_all(&out).await?;
                        }
                        None => write.write_all(b"430 no such article\r\n").await?,
                    }
                }
                "QUIT" => {
                    write.write_all(b"205 bye\r\n").await?;
                    return Ok(());
                }
                _ => write.write_all(b"500 unknown command\r\n").await?,
            }
        }
        Ok(())
    }
}

/// Wrap NZB `<file>` entries in a complete NZB document.
pub fn nzb_document(entries: &[&str], password: Option<&str>) -> String {
    let head = password.map(|p| format!("<head><meta type=\"password\">{p}</meta></head>")).unwrap_or_default();
    format!(
        "<?xml version=\"1.0\"?><nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">{head}{}</nzb>",
        entries.concat()
    )
}
