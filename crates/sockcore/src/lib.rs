//! sockcore: the pieces every service shares, with no game in them.
//!
//! The rule this crate exists to enforce: a game implements each feature
//! once, keyed on opaque principal strings, and reads at a seam made of
//! files on disk and whatever local channel it offers. The services fill
//! that seam. Nothing in here needs the game to understand a DID, a
//! handle, an HTTP URL or a ticket, and nothing in here speaks to one:
//! pd's side lives in the `pdseam` crate, in fojo-seam.
//!
//! - [`principal`]: the `account:` / `pk:` / `uuid:` strings a game compares.
//! - [`servers`]: `servers.json`, the directory file the operator publishes.
//! - [`rows`]: entries turned into what a browser draws: liveness, stale,
//!   who signed the build, and the filters.
//!   (all three live in the `listing` crate, which builds for a browser
//!   too, and are re-exported here so nothing that used them has to change.)
//! - [`standing`]: a file of principals the services keep for the game.
//! - [`ticket`]: the signed sign-in ticket `auth` issues and servers check.
//! - [`pass`]: the long-lived sign-in, bound to a key on the player's machine.
//! - [`wire`]: the prefixes a deployment writes on its tickets and passes.
//! - [`verdict`]: checking a joining player's ticket or pass.
//! - [`http`]: the one HTTP knob shared by every service, `SOCK_CA_BUNDLE`.

pub mod http;
pub mod pass;
pub mod standing;
pub mod ticket;
pub mod verdict;
pub mod wire;

pub use wire::Wire;

pub use listing::{principal, rows, servers, NET_DEFAULT_PORT};
