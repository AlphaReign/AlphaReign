//! AlphaReign's Usenet engine: NZB files, NNTP connections, yEnc decoding and file assembly.

pub mod content;
pub mod engine;
pub mod fake;
pub mod fetch;
pub mod nntp;
pub mod nzb;
pub mod post;
pub mod rarpeek;
pub mod yenc;

#[derive(Debug, thiserror::Error)]
pub enum UsenetError {
    #[error("the NZB file is not usable: {0}")]
    BadNzb(String),
    #[error("the article is damaged: {0}")]
    BadArticle(String),
    #[error("no Usenet server is set up")]
    NoServer,
    #[error("the download was cancelled")]
    Cancelled,
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Db(#[from] ar_db::DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] ar_db::rusqlite::Error),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("the server could not be used: {0}")]
    Server(String),
    #[error("the NZB file {0}")]
    Nzb(String),
    /// The indexer gives no more files for now: HTTP 429, or the newznab errors 500 and 501.
    #[error("the indexer gives no more NZB files for now: {0}")]
    IndexerLimit(String),
    #[error("not enough disk space: {} GB are needed and {} GB are free", needed / 1_073_741_824, free / 1_073_741_824)]
    NoSpace { needed: u64, free: u64 },
    #[error("no Usenet server could be reached ({0})")]
    ServersDown(String),
    #[error("the release is incomplete: {0}")]
    Incomplete(String),
    #[error("{0}")]
    Unpack(String),
    /// A helper program did not end by itself while it unpacked or repaired. That says nothing sure about the release.
    #[error("{0}")]
    BrokeOff(String),
    /// Its files begin like nothing that could be used.
    #[error("the post cannot be used: {0}")]
    Useless(String),
    /// Its videos are other episodes than the one it was taken for.
    #[error("{0}")]
    OtherEpisodes(String),
    /// A fault in AlphaReign itself. The release may be fine.
    #[error("a fault in AlphaReign stopped it: {0}")]
    Fault(String),
}

pub use engine::{Download, Outcome, QueueSummary, ServerInfo, ServerInput, Usenet};
