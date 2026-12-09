//! AniDB: knows anime files by their content. AlphaReign hashes a file, asks AniDB which anime,
//! episode and release group it is, and can note it in the account's MyList.

pub mod client;
pub mod ed2k;
pub mod mapping;
pub mod titles;

pub use client::{AniDb, AniDbError, AnimeInfo, EpisodeInfo, FileInfo, parse_anime, parse_episode};
