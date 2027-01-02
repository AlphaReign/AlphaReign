//! A news server connection: connect, sign in, fetch article bodies.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_ARTICLE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Server {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: String,
    pub password: String,
    pub connections: usize,
    /// 0 is tried first; higher numbers are backups.
    pub priority: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum NntpError {
    /// The server does not have this article. Another server may.
    #[error("the server does not have the article")]
    Missing,
    /// The server says that the article follows, and then nothing comes but a blank line: what was in it is gone there.
    /// The same as missing.
    #[error("the server sent an empty article")]
    Empty,
    #[error("the server refused the user name or password")]
    BadLogin,
    #[error("the server answered: {0}")]
    Refused(String),
    #[error("the connection failed: {0}")]
    Io(String),
}

impl From<std::io::Error> for NntpError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub struct Connection {
    stream: BufReader<Box<dyn Stream>>,
    line: Vec<u8>,
}

fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            Arc::new(ClientConfig::builder().with_root_certificates(roots).with_no_client_auth())
        })
        .clone()
}

async fn timed<T>(
    limit: Duration,
    what: &str,
    future: impl Future<Output = std::io::Result<T>>,
) -> Result<T, NntpError> {
    match tokio::time::timeout(limit, future).await {
        Ok(result) => Ok(result?),
        Err(_) => Err(NntpError::Io(format!("{what} took too long"))),
    }
}

impl Connection {
    /// Connect and sign in.
    pub async fn open(server: &Server) -> Result<Self, NntpError> {
        let tcp = timed(CONNECT_TIMEOUT, "connecting", TcpStream::connect((server.host.as_str(), server.port))).await?;
        tcp.set_nodelay(true).ok();
        let stream: Box<dyn Stream> = if server.tls {
            let name = ServerName::try_from(server.host.clone())
                .map_err(|_| NntpError::Io(format!("{} is not a valid host name for TLS", server.host)))?;
            Box::new(
                timed(CONNECT_TIMEOUT, "the TLS handshake", TlsConnector::from(tls_config()).connect(name, tcp))
                    .await?,
            )
        } else {
            Box::new(tcp)
        };
        let mut connection =
            Self { stream: BufReader::with_capacity(256 * 1024, stream), line: Vec::with_capacity(1024) };

        let (code, text) = connection.status().await?;
        if code != 200 && code != 201 {
            return Err(NntpError::Refused(text));
        }
        if !server.username.is_empty() {
            if server.username.contains(['\r', '\n', '\0']) || server.password.contains(['\r', '\n', '\0']) {
                return Err(NntpError::BadLogin);
            }
            let (code, text) = connection.command(&format!("AUTHINFO USER {}", server.username)).await?;
            match code {
                281 => {}
                381 => {
                    let (code, text) = connection.command(&format!("AUTHINFO PASS {}", server.password)).await?;
                    match code {
                        281 => {}
                        481 | 482 | 502 => return Err(NntpError::BadLogin),
                        _ => return Err(NntpError::Refused(text)),
                    }
                }
                481 | 482 | 502 => return Err(NntpError::BadLogin),
                _ => return Err(NntpError::Refused(text)),
            }
        }
        Ok(connection)
    }

    async fn read_line(&mut self, what: &str) -> Result<usize, NntpError> {
        self.line.clear();
        let read = timed(
            READ_TIMEOUT,
            what,
            (&mut self.stream).take(MAX_LINE_BYTES as u64 + 1).read_until(b'\n', &mut self.line),
        )
        .await?;
        if self.line.len() > MAX_LINE_BYTES {
            return Err(NntpError::Io("the server sent an oversized line".into()));
        }
        Ok(read)
    }

    async fn status(&mut self) -> Result<(u16, String), NntpError> {
        let read = self.read_line("waiting for the server").await?;
        if read == 0 {
            return Err(NntpError::Io("the server closed the connection".into()));
        }
        let text = String::from_utf8_lossy(&self.line).trim_end().to_string();
        let code = text.get(..3).and_then(|c| c.parse().ok()).ok_or_else(|| NntpError::Refused(text.clone()))?;
        Ok((code, text))
    }

    async fn command(&mut self, line: &str) -> Result<(u16, String), NntpError> {
        if line.contains(['\r', '\n', '\0']) {
            return Err(NntpError::Io("invalid control characters in NNTP command".into()));
        }
        timed(READ_TIMEOUT, "sending a command", async {
            self.stream.get_mut().write_all(line.as_bytes()).await?;
            self.stream.get_mut().write_all(b"\r\n").await?;
            self.stream.get_mut().flush().await
        })
        .await?;
        self.status().await
    }

    /// Fetch the body of an article, with the NNTP dot-stuffing removed.
    pub async fn body(&mut self, message_id: &str) -> Result<Vec<u8>, NntpError> {
        if message_id.is_empty() || message_id.contains(['\r', '\n', '\0', '<', '>']) {
            return Err(NntpError::Missing);
        }
        let (code, text) = self.command(&format!("BODY <{message_id}>")).await?;
        match code {
            222 => {}
            430 | 423 | 420 => return Err(NntpError::Missing),
            _ => return Err(NntpError::Refused(text)),
        }
        let mut body = Vec::with_capacity(800 * 1024);
        loop {
            let read = self.read_line("reading an article").await?;
            if read == 0 {
                return Err(NntpError::Io("the server closed the connection inside an article".into()));
            }
            if self.line == b".\r\n" || self.line == b".\n" {
                if body.iter().all(u8::is_ascii_whitespace) {
                    return Err(NntpError::Empty);
                }
                return Ok(body);
            }
            // A line that starts with a dot is sent with a second dot in front.
            let line = if self.line.starts_with(b"..") { &self.line[1..] } else { &self.line[..] };
            if body.len().saturating_add(line.len()) > MAX_ARTICLE_BYTES {
                return Err(NntpError::Io("the article exceeds the maximum allowed size".into()));
            }
            body.extend_from_slice(line);
        }
    }

    pub async fn quit(mut self) {
        let _ = tokio::time::timeout(Duration::from_secs(2), self.command("QUIT")).await;
    }
}

/// Check that a server accepts the connection and the sign-in.
pub async fn test(server: &Server) -> Result<(), NntpError> {
    Connection::open(server).await?.quit().await;
    Ok(())
}
