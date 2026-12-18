//! Verdicts: answer pd's `join` events by checking the ticket, or the
//! pass and its proof ([`crate::pass`]), offline against auth's public key.
//! pd never sees the key or the DID format; it gets `accept account:<did>`
//! or `deny <reason>`.
//!
//! Two things answer joins and both use this: the sidecar beside a
//! dedicated server, and `fojo-helper verify` beside a player's own host.
//! [`decide`] is the check and [`run`] the loop that keeps a subscription
//! alive and puts the answers on the intercom; each caller hands [`run`]
//! its own way of reaching a verdict.

use std::path::PathBuf;
use std::time::Duration;

use crate::intercom::{ApiInfo, Event, Intercom};
use crate::pass::{self, PassError, Revoked};
use crate::ticket::Ticket;
use crate::wire::Wire;
use chrono::{DateTime, Utc};
use ed25519_dalek::VerifyingKey;
use tokio::sync::watch;

/// How much clock disagreement with auth to tolerate on `iat`.
pub const SKEW_SECS: i64 = 60;
/// How often to renew the event subscription (lease is ~30 s).
pub const SUBSCRIBE_EVERY: Duration = Duration::from_secs(20);
/// How often to look at `api.json` for a restarted pd.
pub const API_JSON_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Accept { did: String },
    Deny { reason: String },
}

/// A join event we can answer: its id and what to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinVerdict {
    pub joinid: u64,
    pub decision: Decision,
}

/// Turn a `join` event into a verdict. `None` for events that are not
/// joins or that carry no usable `joinid` (nothing to answer).
///
/// The `ticket` field holds a ten-minute ticket or a pass with its proof;
/// the version tag says which. A pass is checked against the challenge pd
/// issued to that client, which rides the event as `nonce` and `serverid`.
/// `revoked` is `None` when the list is configured and could not be read:
/// a pass is then refused (nobody can be told apart from a revoked player),
/// a ticket is not (the list says nothing about tickets).
pub fn decide(
    wire: &Wire,
    event: &Event,
    key: &VerifyingKey,
    now: DateTime<Utc>,
    revoked: Option<&Revoked>,
) -> Option<JoinVerdict> {
    if event.event != "join" {
        return None;
    }
    let joinid = event.rest.get("joinid").and_then(|v| v.as_u64())?;
    let skew = chrono::Duration::seconds(SKEW_SECS);
    let decision = match event.rest.get("ticket").and_then(|v| v.as_str()) {
        None => Decision::Deny {
            reason: "no ticket".into(),
        },
        Some(t) if t.trim().is_empty() => Decision::Deny {
            reason: "no ticket".into(),
        },
        Some(t) if pass::looks_like_pass(wire, t) => {
            let hex = |k: &str| {
                event
                    .rest
                    .get(k)
                    .and_then(|v| v.as_str())
                    .and_then(pass::hex32)
            };
            match (hex("nonce"), hex("serverid"), revoked) {
                (_, _, None) => Decision::Deny {
                    reason: "server cannot read its revoked list".into(),
                },
                (Some(nonce), Some(serverid), Some(revoked)) => {
                    match pass::verify_presented(
                        wire, t, key, now, skew, &nonce, &serverid, revoked,
                    ) {
                        Ok(p) => Decision::Accept { did: p.did },
                        Err(e) => Decision::Deny {
                            reason: pass_deny_reason(&e),
                        },
                    }
                }
                // a pd too old to send its challenge along: nothing to
                // check the proof against, and a pass without a checked
                // proof is a bearer string good for a month
                _ => Decision::Deny {
                    reason: "this server cannot check a pass".into(),
                },
            }
        }
        Some(t) => match Ticket::verify(wire, t, key, now, skew) {
            Ok(ticket) => Decision::Accept { did: ticket.did },
            Err(e) => Decision::Deny {
                reason: deny_reason(&e),
            },
        },
    };
    Some(JoinVerdict { joinid, decision })
}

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

/// Short, one-line, no spaces that would confuse the console grammar more
/// than they must.
fn deny_reason(e: &crate::ticket::TicketError) -> String {
    use crate::ticket::TicketError::*;
    match e {
        Malformed => "bad ticket".into(),
        Version(_) => "ticket version".into(),
        Signature => "bad signature".into(),
        Expired(_) => "ticket expired".into(),
        NotYet(_) => "ticket not yet valid".into(),
    }
}

/// The console line for a verdict; the grammar itself lives in
/// [`Intercom::verdict_line`].
pub fn verdict_line(v: &JoinVerdict) -> String {
    match &v.decision {
        Decision::Accept { did } => Intercom::verdict_line(v.joinid, true, Some(did), false, None),
        Decision::Deny { reason } => {
            Intercom::verdict_line(v.joinid, false, None, false, Some(reason))
        }
    }
}

/// The verdict loop: keep the subscription alive, answer joins, never
/// panic on what pd sends. Owns its own socket so its event stream never
/// swallows a reply meant for the directory loop. A pd restart (new port,
/// new token) is picked up from `api_json`: the file is looked at every
/// `API_JSON_EVERY` and a change rebuilds the socket at once, so a join
/// right after a restart is not left unanswered until the next renewal.
/// A subscribe that gets no reply rebuilds it too.
///
/// `decider` turns each event into a verdict, `None` for nothing to answer.
/// It runs on the loop, so it must not block: anything slow it needs (a
/// key off the network) is fetched elsewhere and handed in.
pub async fn run<F>(api_json: PathBuf, mut decider: F, mut shutdown: watch::Receiver<bool>)
where
    F: FnMut(&Event) -> Option<JoinVerdict>,
{
    let mut ic: Option<Intercom> = None;
    // the api.json last tried, answered or not. a pd that is gone leaves
    // its file behind; that one is retried at the renewal, not every look.
    let mut tried: Option<ApiInfo> = None;
    // events that arrived while an exec was waiting for its reply
    let mut pending: Vec<Event> = Vec::new();
    let mut next_subscribe = tokio::time::Instant::now();
    let mut next_look = next_subscribe;
    loop {
        let now = tokio::time::Instant::now();
        if now >= next_look {
            next_look = now + API_JSON_EVERY;
            // a half-written file does not parse; the next look reads it whole
            if let Ok(info) = ApiInfo::load(&api_json) {
                if tried.as_ref() != Some(&info) {
                    if ic.is_some() {
                        tracing::info!("verdict: api.json changed, pd restarted");
                    }
                    ic = None;
                    next_subscribe = now;
                }
            }
        }
        if now >= next_subscribe {
            next_subscribe = now + SUBSCRIBE_EVERY;
            let ok = match &ic {
                Some(ic) => match ic.exec("subscribe", Some(&mut pending)).await {
                    Ok(_) => {
                        tracing::debug!("verdict: subscribed");
                        true
                    }
                    Err(e) => {
                        tracing::warn!("verdict: subscribe failed: {e}");
                        false
                    }
                },
                None => false,
            };
            if !ok {
                pending.clear();
                ic = None;
                match ApiInfo::load(&api_json) {
                    Ok(info) => {
                        match Intercom::connect(&info).await {
                            Ok(new) => match new.exec("subscribe", Some(&mut pending)).await {
                                Ok(_) => {
                                    tracing::info!("verdict: reconnected to the intercom");
                                    ic = Some(new);
                                }
                                Err(e) => tracing::warn!("verdict: reconnect: {e}"),
                            },
                            Err(e) => tracing::warn!("verdict: reconnect: {e}"),
                        }
                        tried = Some(info);
                    }
                    Err(e) => {
                        tracing::warn!("verdict: reconnect: reading {}: {e}", api_json.display())
                    }
                }
            }
        }
        let Some(ic) = &ic else {
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(1)) => continue,
            }
        };
        let event = if pending.is_empty() {
            let wait = next_subscribe
                .saturating_duration_since(tokio::time::Instant::now())
                .min(Duration::from_secs(1));
            let got = tokio::select! {
                _ = shutdown.changed() => return,
                r = ic.next_event(wait) => r,
            };
            match got {
                Ok(Some(e)) => e,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!("verdict: intercom read failed: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            }
        } else {
            pending.remove(0)
        };
        let verdict = decider(&event);
        let Some(v) = verdict else {
            if event.event == "join" {
                tracing::warn!(
                    "verdict: join event without a usable joinid: {:?}",
                    event.rest
                );
            } else {
                tracing::debug!("verdict: ignoring event {:?}", event.event);
            }
            continue;
        };
        match ic.exec(&verdict_line(&v), Some(&mut pending)).await {
            Ok(_) => tracing::info!(joinid = v.joinid, "verdict: {:?}", v.decision),
            Err(e) => tracing::warn!(
                joinid = v.joinid,
                "verdict: could not answer ({:?}): {e}",
                v.decision
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intercom::{Incoming, Intercom};
    use crate::ticket::keys;

    fn event(json: &str) -> Event {
        match Intercom::parse_incoming(json.as_bytes()).unwrap() {
            Incoming::Event(e) => e,
            _ => panic!("not an event"),
        }
    }

    #[test]
    fn good_ticket_accepts_with_did() {
        let k = keys::generate();
        let t = Ticket::new("did:plc:abc", None, chrono::Duration::minutes(5))
            .sign(&crate::Wire::FOJO, &k);
        let e = event(&format!(r#"{{"event":"join","joinid":7,"ticket":"{t}"}}"#));
        let v = decide(
            &crate::Wire::FOJO,
            &e,
            &k.verifying_key(),
            Utc::now(),
            Some(&Revoked::default()),
        )
        .unwrap();
        assert_eq!(v.joinid, 7);
        assert_eq!(
            v.decision,
            Decision::Accept {
                did: "did:plc:abc".into()
            }
        );
    }

    /// a join event carrying a pass, the way pd sends it: the token in
    /// `ticket`, the challenge it issued in `nonce` and `serverid`
    fn pass_event(token: &str, nonce: &[u8; 32], serverid: &[u8; 32]) -> Event {
        event(&format!(
            r#"{{"event":"join","joinid":9,"ticket":"{token}","nonce":"{}","serverid":"{}"}}"#,
            pass::to_hex(nonce),
            pass::to_hex(serverid)
        ))
    }

    #[test]
    fn pass_with_proof_accepts_and_everything_else_denies() {
        use crate::pass::Pass;
        let auth = keys::generate();
        let device = keys::generate();
        let (n, sid) = ([3u8; 32], [4u8; 32]);
        let p = Pass::new(
            "did:plc:abc",
            None,
            &device.verifying_key(),
            chrono::Duration::days(30),
        );
        let s = p.sign(&crate::Wire::FOJO, &auth);
        let token = pass::present(&crate::Wire::FOJO, &s, &device, &n, &sid);
        let none = Revoked::default();
        let verdict = |e: &Event, r: &Revoked| {
            decide(
                &crate::Wire::FOJO,
                e,
                &auth.verifying_key(),
                Utc::now(),
                Some(r),
            )
            .unwrap()
            .decision
        };
        let deny = |why: &str| Decision::Deny { reason: why.into() };

        assert_eq!(
            verdict(&pass_event(&token, &n, &sid), &none),
            Decision::Accept {
                did: "did:plc:abc".into()
            }
        );
        // the same bytes at another join, or at another server
        assert_eq!(
            verdict(&pass_event(&token, &[5; 32], &sid), &none),
            deny("pass proof does not match")
        );
        assert_eq!(
            verdict(&pass_event(&token, &n, &[5; 32]), &none),
            deny("pass proof does not match")
        );
        // the pass with no proof: a copy off the wire
        assert_eq!(
            verdict(&pass_event(&s, &n, &sid), &none),
            deny("pass without proof")
        );
        // revoked
        let list = Revoked::parse(&p.key);
        assert_eq!(
            verdict(&pass_event(&token, &n, &sid), &list),
            deny("this sign-in was revoked - sign in again")
        );
        // a pd that does not send its challenge along
        let e = event(&format!(
            r#"{{"event":"join","joinid":9,"ticket":"{token}"}}"#
        ));
        assert_eq!(verdict(&e, &none), deny("this server cannot check a pass"));
        // the list could not be read: passes stop, tickets do not
        let unread = |e: &Event| {
            decide(
                &crate::Wire::FOJO,
                e,
                &auth.verifying_key(),
                Utc::now(),
                None,
            )
            .unwrap()
            .decision
        };
        assert_eq!(
            unread(&pass_event(&token, &n, &sid)),
            deny("server cannot read its revoked list")
        );
        let t2 = Ticket::new("did:plc:t", None, chrono::Duration::minutes(5))
            .sign(&crate::Wire::FOJO, &auth);
        assert_eq!(
            unread(&pass_event(&t2, &n, &sid)),
            Decision::Accept {
                did: "did:plc:t".into()
            }
        );
        // a ticket still works beside it, with or without the challenge
        let t = Ticket::new("did:plc:t", None, chrono::Duration::minutes(5))
            .sign(&crate::Wire::FOJO, &auth);
        assert_eq!(
            verdict(&pass_event(&t, &n, &sid), &none),
            Decision::Accept {
                did: "did:plc:t".into()
            }
        );
    }

    #[test]
    fn no_ticket_denies() {
        let k = keys::generate();
        let e = event(r#"{"event":"join","joinid":1}"#);
        let v = decide(
            &crate::Wire::FOJO,
            &e,
            &k.verifying_key(),
            Utc::now(),
            Some(&Revoked::default()),
        )
        .unwrap();
        assert_eq!(
            v.decision,
            Decision::Deny {
                reason: "no ticket".into()
            }
        );
        let e = event(r#"{"event":"join","joinid":1,"ticket":""}"#);
        assert_eq!(
            decide(
                &crate::Wire::FOJO,
                &e,
                &k.verifying_key(),
                Utc::now(),
                Some(&Revoked::default())
            )
            .unwrap()
            .decision,
            Decision::Deny {
                reason: "no ticket".into()
            }
        );
    }

    #[test]
    fn wrong_key_and_expired_deny() {
        let k = keys::generate();
        let other = keys::generate();
        let t = Ticket::new("did:plc:abc", None, chrono::Duration::minutes(5))
            .sign(&crate::Wire::FOJO, &other);
        let e = event(&format!(r#"{{"event":"join","joinid":2,"ticket":"{t}"}}"#));
        assert_eq!(
            decide(
                &crate::Wire::FOJO,
                &e,
                &k.verifying_key(),
                Utc::now(),
                Some(&Revoked::default())
            )
            .unwrap()
            .decision,
            Decision::Deny {
                reason: "bad signature".into()
            }
        );
        let t = Ticket::new("did:plc:abc", None, chrono::Duration::minutes(5))
            .sign(&crate::Wire::FOJO, &k);
        let e = event(&format!(r#"{{"event":"join","joinid":2,"ticket":"{t}"}}"#));
        let later = Utc::now() + chrono::Duration::hours(1);
        assert_eq!(
            decide(
                &crate::Wire::FOJO,
                &e,
                &k.verifying_key(),
                later,
                Some(&Revoked::default())
            )
            .unwrap()
            .decision,
            Decision::Deny {
                reason: "ticket expired".into()
            }
        );
        let e = event(r#"{"event":"join","joinid":2,"ticket":"garbage"}"#);
        assert_eq!(
            decide(
                &crate::Wire::FOJO,
                &e,
                &k.verifying_key(),
                Utc::now(),
                Some(&Revoked::default())
            )
            .unwrap()
            .decision,
            Decision::Deny {
                reason: "bad ticket".into()
            }
        );
    }

    #[test]
    fn verdict_lines_match_the_intercom_grammar() {
        let a = JoinVerdict {
            joinid: 7,
            decision: Decision::Accept {
                did: "did:plc:abc".into(),
            },
        };
        assert_eq!(verdict_line(&a), "verdict 7 accept account:did:plc:abc");
        let d = JoinVerdict {
            joinid: 8,
            decision: Decision::Deny {
                reason: "no ticket".into(),
            },
        };
        assert_eq!(verdict_line(&d), "verdict 8 deny no ticket");
    }

    #[test]
    fn malformed_and_foreign_events_are_skipped() {
        let k = keys::generate();
        assert!(decide(
            &crate::Wire::FOJO,
            &event(r#"{"event":"join"}"#),
            &k.verifying_key(),
            Utc::now(),
            Some(&Revoked::default())
        )
        .is_none());
        assert!(decide(
            &crate::Wire::FOJO,
            &event(r#"{"event":"join","joinid":"seven"}"#),
            &k.verifying_key(),
            Utc::now(),
            Some(&Revoked::default())
        )
        .is_none());
        assert!(decide(
            &crate::Wire::FOJO,
            &event(r#"{"event":"join","joinid":-1}"#),
            &k.verifying_key(),
            Utc::now(),
            Some(&Revoked::default())
        )
        .is_none());
        assert!(decide(
            &crate::Wire::FOJO,
            &event(r#"{"event":"leave","joinid":3}"#),
            &k.verifying_key(),
            Utc::now(),
            Some(&Revoked::default())
        )
        .is_none());
    }
}
