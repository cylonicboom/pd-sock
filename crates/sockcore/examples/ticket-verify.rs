//! does this ticket verify against this key? the check the sidecar makes on
//! a join, as a command, so a script can make it too (fojo-seam's
//! deploy/ci.sh does).
//!
//!   curl --cacert lan/certs/rootCA.pem https://auth.fojo.lan/pubkey > auth.pub
//!   cargo run -q -p sockcore --example ticket-verify -- auth.pub "$(fojo-helper ticket)"
//!
//! the ticket is the second argument, or stdin when there is none. prints
//! the did and exits 0, or says why not and exits 1. an example and not a
//! helper subcommand on purpose: the helper holds no copy of auth's key
//! and labels everything it decodes "unverified".

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use chrono::{Duration, Utc};
use sockcore::ticket::{keys, Ticket};

/// the same tolerance the sidecar gives auth's clock (verdict::SKEW_SECS).
const SKEW_SECS: i64 = 60;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(pubkey) = args.next() else {
        eprintln!("usage: ticket-verify <auth pubkey pem> [ticket]   (ticket on stdin if absent)");
        return ExitCode::from(2);
    };
    let ticket = match args.next() {
        Some(t) => t,
        None => {
            let mut s = String::new();
            if let Err(e) = std::io::stdin().read_to_string(&mut s) {
                eprintln!("ticket-verify: reading stdin: {e}");
                return ExitCode::from(2);
            }
            s
        }
    };
    let key = match keys::load_verifying(Path::new(&pubkey)) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("ticket-verify: {pubkey}: {e:#}");
            return ExitCode::from(2);
        }
    };
    match Ticket::verify(
        &sockcore::Wire::FOJO,
        &ticket,
        &key,
        Utc::now(),
        Duration::seconds(SKEW_SECS),
    ) {
        Ok(t) => {
            println!(
                "verified: did={} handle={} exp={}",
                t.did,
                t.handle.as_deref().unwrap_or("-"),
                t.exp.to_rfc3339()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ticket-verify: refused: {e}");
            ExitCode::FAILURE
        }
    }
}
