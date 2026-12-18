//! pdseam: pd's side of the seam the services fill.
//!
//! sockcore holds what any game could use: principals, tickets, passes,
//! the check behind a verdict. This crate is how fojo's services reach
//! pd in particular, and nothing else in the workspace speaks pd:
//!
//! - [`intercom`]: the loopback UDP API port on pd (`api.json`, token,
//!   request ids, events).
//! - [`diary`]: the `CAPTAIN …` lines pd writes to its log.
//! - [`verdict`]: answering pd's `join` events, for the sidecar and the
//!   helper alike.

pub mod diary;
pub mod intercom;
pub mod verdict;

/// Wire protocol version this build of the services was written against
/// (`NET_PROTOCOL_VER` in fojo-net `port/include/net/net.h`). Only used to
/// label things; the services never speak the game wire.
pub const NET_PROTOCOL_VER: u32 = 93;
