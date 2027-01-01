//! What may stand in the log. Every line passes here last, whoever wrote it: AlphaReign, the torrent engine or
//! another library. Addresses are cut down to the host, because a tracker has a person's key in the path, an indexer
//! in the query and a proxy before the host; and what is named like a key loses its value.

use std::borrow::Cow;
use std::io::Write;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use tracing_subscriber::fmt::MakeWriter;

/// What these write at `debug` and `trace` are whole requests and cookies, in forms of their own.
pub const QUIET: &str = "tower_http=warn,hyper=warn,h2=info,cookie_store=info,rustls=info";

/// Everything up to a blank, a quote, an angle bracket or a colour code belongs to an address.
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)([a-z][a-z0-9+.-]*:(?:\\?/){2,})([^\s"<>\x1b]*)"#).expect("the pattern is right")
});
/// An address inside another: `http%3A%2F%2F…`, also encoded more than once.
static ENCODED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)[a-z][a-z0-9+.-]*%(?:25)*3a(?:%(?:25)*2f|/){2}[^\s"<>\x1b]*"#).expect("the pattern is right")
});
static MAGNET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)magnet:[^\s"<>\x1b]*"#).expect("the pattern is right"));
/// An address as the web library prints it for a programmer: `Url { scheme: "http", …, path: "/…" }`.
static IN_PIECES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)Url \{ scheme: .*?fragment: (?:None|Some\("[^"]*"\)) \}"#).expect("the pattern is right")
});
/// `passkey=…`, `"apiKey": "…"`, `cookie: …`; with colour codes between on a terminal.
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    let code = r"(?:\x1b\[[0-9;]*m)*";
    let value = r#"(?:Some\()?(?:\\?"(?:[^"\\]|\\[^"])*|[^\s&",;)}\x1b]+)"#;
    Regex::new(&format!(
        r#"(?i)((?:api[_-]?key|pass[_-]?key|auth[_-]?key|torrent[_-]?pass|password|passwd|secret|token)\\?"?{code}\s*[=:]\s*{code}){value}|((?:cookie|authorization)\\?"?{code}\s*[=:]\s*{code})[^\r\n\x1b]+"#
    ))
    .expect("the pattern is right")
});

/// Scheme and host; for the rest stand three dots.
fn only_host(found: &Captures) -> String {
    let (scheme, all) = (&found[1], &found[2]);
    // The sentence goes on after the address.
    let text = all.trim_end_matches([')', ']', '}', ',', ';', ':', '.', '\'', '`']);
    let sentence = &all[text.len()..];
    let end = text.find(['/', '\\', '?', '#']).unwrap_or(text.len());
    let (host, rest) = (&text[..end], &text[end..]);
    let host = host.rsplit('@').next().unwrap_or_default();
    // "[::1" without its bracket, which was taken for the sentence's.
    let (host, sentence) = match sentence.strip_prefix(']') {
        Some(after) if host.starts_with('[') && !host.contains(']') => (format!("{host}]"), after),
        _ => (host.to_string(), sentence),
    };
    let port = host.rsplit_once(':').map_or("", |(_, port)| port.trim_end_matches(']'));
    let is_port = port.is_empty() || host.ends_with(']') || port.chars().all(|c| c.is_ascii_digit());
    // A password with a slash in it, typed as it is: what looks like the host is the name and half the password.
    if !is_port || rest.contains('@') {
        return format!("{scheme}...{sentence}");
    }
    let more = if rest.trim_matches(['/', '\\']).is_empty() { rest } else { "/..." };
    format!("{scheme}{host}{more}{sentence}")
}

/// A line of the log as it may be kept.
pub fn shortened(line: &str) -> Cow<'_, str> {
    let mut line = Cow::Borrowed(line);
    let mut pass = |pattern: &Regex, with: &dyn Fn(&Captures) -> String| {
        if let Cow::Owned(new) = pattern.replace_all(&line, |found: &Captures| with(found)) {
            line = Cow::Owned(new);
        }
    };
    pass(&IN_PIECES, &|_| "Url { ... }".into());
    pass(&MAGNET, &|_| "magnet:...".into());
    pass(&ADDRESS, &only_host);
    pass(&ENCODED, &|_| "(an address)".into());
    pass(&NAMED, &|found| format!("{}...", found.get(1).or(found.get(2)).map_or("", |name| name.as_str())));
    line
}

/// Where the log goes, with every line shortened on its way.
pub struct Shortened<W>(pub W);

impl<'a, W: MakeWriter<'a>> MakeWriter<'a> for Shortened<W> {
    type Writer = Entry<W::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        Entry { to: self.0.make_writer(), text: Vec::new() }
    }
}

/// One entry. It is written when it is whole, so that nothing is missed between two parts of it.
pub struct Entry<W: Write> {
    to: W,
    text: Vec<u8>,
}

impl<W: Write> Write for Entry<W> {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.text.extend_from_slice(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<W: Write> Drop for Entry<W> {
    fn drop(&mut self) {
        if !self.text.is_empty() {
            let _ = self.to.write_all(shortened(&String::from_utf8_lossy(&self.text)).as_bytes());
            let _ = self.to.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn an_address_is_cut_down_to_its_host() {
        for (line, kept) in [
            ("tracker=http://t.test:80/hush/announce sent", "tracker=http://t.test:80/... sent"),
            ("tracker=udp://t.test:80/announce/hush}", "tracker=udp://t.test:80/...}"),
            ("for url (http://t.test/a?passkey=hush&b=1): refused", "for url (http://t.test/...): refused"),
            (r#"url: "https://t.test?apikey=hush", next"#, r#"url: "https://t.test/...", next"#),
            ("proxy socks5h://sample:hush@proxy.lan:1080", "proxy socks5h://proxy.lan:1080"),
            ("key https://hush@t.test/", "key https://t.test/"),
            ("http://sample:hu/sh@t.test/x.", "http://...."),
            ("at http://[::1]:8282/hush, and http://[::1]", "at http://[::1]:8282/..., and http://[::1]"),
            (r#"{"u":"http:\/\/t.test\/hush"}"#, r#"{"u":"http:\/\/t.test/..."}"#),
            ("magnet:?xt=urn:btih:00&tr=http%3A%2F%2Ft.test%2Fhush end", "magnet:... end"),
            ("tr=http%3a%2f%2ft.test%2fhush%2fannounce end", "tr=(an address) end"),
            ("u=http%253A%252F%252Ft.test%252Fhush end", "u=(an address) end"),
            (
                r#"Url { scheme: "http", username: "", password: Some("hush"), host: Some(Domain("t.test")), port: None, path: "/hush", query: None, fragment: None } end"#,
                "Url { ... } end",
            ),
            ("GET /announce?passkey=hush&left=0", "GET /announce?passkey=...&left=0"),
            (r#"{"apiKey": "hu sh", "a": 1}"#, r#"{"apiKey": ...", "a": 1}"#),
            (r#"password: Some("hush") }"#, r#"password: ...") }"#),
            ("X-Plex-Token: hush", "X-Plex-Token: ..."),
            ("cookie: a=hush; b=hush", "cookie: ..."),
            ("Authorization: Bearer hush", "Authorization: ..."),
            ("\x1b[3mapi_key\x1b[0m\x1b[2m=\x1b[0mhush\x1b[0m", "\x1b[3mapi_key\x1b[0m\x1b[2m=\x1b[0m...\x1b[0m"),
            // Nothing in these is a secret, and they help.
            ("open http://localhost:8282 in a browser", "open http://localhost:8282 in a browser"),
            (
                "setting changed setting=metadata.tmdb_api_key by=sample",
                "setting changed setting=metadata.tmdb_api_key by=sample",
            ),
            ("file=/media/Films/A Film: Part 2 (1999)/a.mkv", "file=/media/Films/A Film: Part 2 (1999)/a.mkv"),
        ] {
            let now = shortened(line);
            assert_eq!(now, kept);
            assert_eq!(shortened(&now), now, "twice is once");
        }
    }

    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<u8>>>);

    impl Write for Kept {
        fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(part);
            Ok(part.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn an_entry_that_comes_in_parts_is_looked_at_whole() {
        let kept = Kept::default();
        let to = kept.clone();
        let log = Shortened(move || to.clone());
        for part in ["GET http:/", "/t.test/hu", "sh/announce\n"] {
            // Three entries: nothing of one is in the next.
            log.make_writer().write_all(part.as_bytes()).unwrap();
        }
        kept.0.lock().unwrap().clear();
        {
            let mut entry = log.make_writer();
            for part in ["GET http:/", "/t.test/hu", "sh/announce\n"] {
                entry.write_all(part.as_bytes()).unwrap();
                entry.flush().unwrap();
            }
        }
        assert_eq!(String::from_utf8(kept.0.lock().unwrap().clone()).unwrap(), "GET http://t.test/...\n");
    }

    /// The same layers as the real log, and what the torrent engine and the web library write.
    #[test]
    fn no_key_is_in_the_log_at_debug_and_trace() {
        for level in ["debug", "trace"] {
            let (file, screen) = (Kept::default(), Kept::default());
            let (to_file, to_screen) = (file.clone(), screen.clone());
            let layers = tracing_subscriber::registry()
                .with(crate::log_filter(level).unwrap())
                .with(
                    tracing_subscriber::fmt::layer().with_ansi(true).with_writer(Shortened(move || to_screen.clone())),
                )
                .with(
                    tracing_subscriber::fmt::layer().with_ansi(false).with_writer(Shortened(move || to_file.clone())),
                );
            tracing::subscriber::with_default(layers, || {
                let tracker = "http://127.0.0.1:1/hush-passkey/announce";
                let span = tracing::debug_span!(target: "librqbit_tracker_comms", "http_tracker", %tracker);
                let _in = span.enter();
                let error = web_error(tracker);
                tracing::debug!(target: "librqbit_tracker_comms", "error calling tracker: {error:#}");
                tracing::trace!(target: "librqbit_tracker_comms", url = %tracker, all = ?[tracker, "udp://t.test/hush"], "starting monitor");
                tracing::debug!(api_key = "hush", "an indexer");
                tracing::trace!(target: "hyper::proto", "GET /hush-passkey/announce");
                tracing::trace!(target: "cookie_store", "inserting a=hush");
            });
            for kept in [file, screen] {
                let text = String::from_utf8(kept.0.lock().unwrap().clone()).unwrap();
                assert!(text.contains("error calling tracker") && text.contains("127.0.0.1:1/..."), "{text}");
                assert_eq!(text.contains("starting monitor"), level == "trace");
                assert!(!text.contains("hush"), "{level}: {text}");
            }
        }
    }

    /// As the web library words it.
    fn web_error(address: &str) -> String {
        format!("error sending request for url ({address}?info_hash=%00&peer_id=x): connection refused")
    }
}
