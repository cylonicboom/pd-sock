//! listing: the server list as data.
//!
//! Everything a face needs to turn the directory into rows: the entry shape
//! (`servers.json`, and what the discovery bot writes), when a row counts as
//! up, and the filters. The helper's CLI and a web page both sit on this, so
//! the row states are defined once.
//!
//! The rule this crate exists to enforce: it does no I/O. No network, no
//! files, and no clock: every function that needs the time takes `now`. That
//! is what lets it build for `wasm32-unknown-unknown` as well as natively.
//!
//! - [`principal`]: the `account:` / `pk:` / `uuid:` strings pd compares.
//! - [`servers`]: the directory file and its entries.
//! - [`rows`]: entries turned into rows: liveness, stale, joinable, filters.

pub mod principal;
pub mod rows;
pub mod servers;

/// `NET_DEFAULT_PORT` in fojo-net.
pub const NET_DEFAULT_PORT: u16 = 27100;
