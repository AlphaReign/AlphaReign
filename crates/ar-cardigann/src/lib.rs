//! Reads the indexer definitions that Jackett and Prowlarr use (the "Cardigann" format) and
//! searches the sites they describe. AlphaReign does not ship the definitions: an install fetches
//! them itself.

pub mod engine;
pub mod filters;
pub mod select;
pub mod store;
pub mod template;

pub use engine::{
    CardigannError, Definition, Found, Query, Setting, fetch_torrent, resolve_download, search, set_flaresolverr,
};
pub use store::Store;
