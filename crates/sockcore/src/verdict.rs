//! Verdicts: is the player at the door who they say they are?
//!
//! A joining player hands over one string: a ten-minute ticket, or a pass
//! with its proof ([`crate::pass`]); the wire's prefixes say which. [`check`]
//! answers it offline, against auth's public key, the clock, the revoked
//! list and, for a pass, the challenge this server gave that player.
//!
//! How the string reaches the checker and how the answer gets back is the
//! game's business. pd's is fojo-seam's `pdseam::verdict`: join events on the
//! intercom, answered with a console line.

use chrono::{DateTime, Utc};
use ed25519_dalek::VerifyingKey;

use crate::pass::{self, PassError, Revoked};
use crate::ticket::{Ticket, TicketError};
use crate::wire::Wire;

/// How much clock disagreement with auth to tolerate on `iat`.
pub const SKEW_SECS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Accept { did: String },
    Deny { reason: String },
}

/// What this server asked the player's machine to sign: a fresh nonce
/// and the server's own id. A pass's proof is checked against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Challenge {
    pub nonce: [u8; 32],
    pub serverid: [u8; 32],
}

/// Check what a joining player handed over.
///
/// `challenge` is `None` when the game did not say what it asked: a pass
/// is then refused, since a pass without a checked proof is a bearer
/// string good for a month. `revoked` is `None` when the list is
/// configured and could not be read: a pass is then refused (nobody can
/// be told apart from a revoked player), a ticket is not (the list says
/// nothing about tickets).
pub fn check(
    wire: &Wire,
    token: Option<&str>,
    challenge: Option<&Challenge>,
    key: &VerifyingKey,
    now: DateTime<Utc>,
    revoked: Option<&Revoked>,
) -> Decision {
    let skew = chrono::Duration::seconds(SKEW_SECS);
    match token {
        None => Decision::Deny {
            reason: "no ticket".into(),
        },
        Some(t) if t.trim().is_empty() => Decision::Deny {
            reason: "no ticket".into(),
        },
        Some(t) if pass::looks_like_pass(wire, t) => match (challenge, revoked) {
            (_, None) => Decision::Deny {
                reason: "server cannot read its revoked list".into(),
            },
            (Some(c), Some(revoked)) => match pass::verify_presented(
                wire,
                t,
                key,
                now,
                skew,
                &c.nonce,
                &c.serverid,
                revoked,
            ) {
                Ok(p) => Decision::Accept { did: p.did },
                Err(e) => Decision::Deny {
                    reason: pass_deny_reason(&e),
                },
            },
            (None, Some(_)) => Decision::Deny {
                reason: "this server cannot check a pass".into(),
            },
        },
        Some(t) => match Ticket::verify(wire, t, key, now, skew) {
            Ok(ticket) => Decision::Accept { did: ticket.did },
            Err(e) => Decision::Deny {
                reason: deny_reason(&e),
            },
        },
    }
}

/// Short and on one line: a game may put it on a console line or a
/// screen.
fn pass_deny_reason(e: &PassError) -> String {
    use PassError::*;
    match e {
        Malformed => "bad pass".into(),
        Version(_) => "pass version".into(),
        Signature => "bad signature".into(),
        Expired(_) => "sign-in ran out - sign in again".into(),
        NotYet(_) => "pass not yet valid".into(),
        Revoked => "this sign-in was revoked - sign in again".into(),
        NoProof => "pass without proof".into(),
        Proof => "pass proof does not match".into(),
    }
}

fn deny_reason(e: &TicketError) -> String {
    use TicketError::*;
    match e {
        Malformed => "bad ticket".into(),
        Version(_) => "ticket version".into(),
        Signature => "bad signature".into(),
        Expired(_) => "ticket expired".into(),
        NotYet(_) => "ticket not yet valid".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pass::Pass;
    use crate::ticket::keys;

    fn deny(reason: &str) -> Decision {
        Decision::Deny {
            reason: reason.into(),
        }
    }

    #[test]
    fn a_ticket_needs_no_challenge() {
        let k = keys::generate();
        let w = Wire::FOJO;
        let t = Ticket::new("did:plc:t", None, chrono::Duration::minutes(5)).sign(&w, &k);
        let vk = k.verifying_key();
        assert_eq!(
            check(
                &w,
                Some(&t),
                None,
                &vk,
                Utc::now(),
                Some(&Revoked::default())
            ),
            Decision::Accept {
                did: "did:plc:t".into()
            }
        );
        // the revoked list says nothing about tickets
        assert_eq!(
            check(&w, Some(&t), None, &vk, Utc::now(), None),
            Decision::Accept {
                did: "did:plc:t".into()
            }
        );
        assert_eq!(
            check(&w, None, None, &vk, Utc::now(), None),
            deny("no ticket")
        );
        assert_eq!(
            check(&w, Some(" "), None, &vk, Utc::now(), None),
            deny("no ticket")
        );
    }

    #[test]
    fn a_pass_needs_its_challenge_and_the_list() {
        let auth = keys::generate();
        let device = keys::generate();
        let w = Wire::new("sock1", "sockp1", "sock-pass-proof-v1").unwrap();
        let p = Pass::new(
            "did:plc:p",
            None,
            &device.verifying_key(),
            chrono::Duration::days(1),
        )
        .sign(&w, &auth);
        let c = Challenge {
            nonce: [3; 32],
            serverid: [4; 32],
        };
        let token = pass::present(&w, &p, &device, &c.nonce, &c.serverid);
        let vk = auth.verifying_key();
        let ok = Revoked::default();
        assert_eq!(
            check(&w, Some(&token), Some(&c), &vk, Utc::now(), Some(&ok)),
            Decision::Accept {
                did: "did:plc:p".into()
            }
        );
        assert_eq!(
            check(&w, Some(&token), None, &vk, Utc::now(), Some(&ok)),
            deny("this server cannot check a pass")
        );
        assert_eq!(
            check(&w, Some(&token), Some(&c), &vk, Utc::now(), None),
            deny("server cannot read its revoked list")
        );
        let other = Challenge {
            nonce: [5; 32],
            ..c
        };
        assert_eq!(
            check(&w, Some(&token), Some(&other), &vk, Utc::now(), Some(&ok)),
            deny("pass proof does not match")
        );
        // under fojo's names it is not a pass at all, and not a ticket either
        assert_eq!(
            check(
                &Wire::FOJO,
                Some(&token),
                Some(&c),
                &vk,
                Utc::now(),
                Some(&ok)
            ),
            deny("ticket version")
        );
    }
}
