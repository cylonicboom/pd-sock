//! sockcore: the pieces every fojo net service shares.
//!
//! The rule this crate exists to enforce: pd implements each feature once,
//! keyed on opaque principal strings, and reads at a seam made of files on
//! disk and one local UDP channel (the intercom). The services fill that
//! seam. Nothing in here speaks to pd any other way, and nothing in here
//! needs pd to understand a DID, a handle, an HTTP URL or a ticket.
//!
//! - [`principal`]: the `account:` / `pk:` / `uuid:` strings pd compares.
//! - [`servers`]: `servers.json`, the directory file the operator publishes.
//!   (both live in the `listing` crate, which builds for a browser too, and
//!   are re-exported here so nothing that used them has to change.)
//! - [`standing`]: the standing-captains file the sidecar owns.
//! - [`intercom`]: the loopback UDP API port on pd (`api.json`, token,
//!   request ids, events).
//! - [`diary`]: the `CAPTAIN …` lines pd writes to its log.
//! - [`ticket`]: the signed sign-in ticket `auth` issues and sidecars check.
//! - [`wire`]: the prefixes a deployment writes on its tickets and passes.
//! - [`http`]: the one HTTP knob shared by every service, `SOCK_CA_BUNDLE`.
//! - [`verdict`]: answering pd's `join` events, for the sidecar and the
//!   helper alike.

pub mod diary;
pub mod http;
pub mod intercom;
pub mod pass;
pub mod standing;
pub mod ticket;
pub mod verdict;
pub mod wire;

pub use wire::Wire;

/// Wire protocol version this build of the services was written against
/// (`NET_PROTOCOL_VER` in fojo-net `port/include/net/net.h`). Only used to
/// label things; the services never speak the game wire.
pub const NET_PROTOCOL_VER: u32 = 93;

pub use listing::{principal, servers, NET_DEFAULT_PORT};
