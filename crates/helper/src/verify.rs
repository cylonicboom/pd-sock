//! `fojo-helper verify`: the sidecar's verdicts, for a player's own host.
//!
//! A player hosting from the game has no sidecar beside it, so when that
//! host says sign-in is required, pd starts this instead (fojo-net
//! host-0003, the Host tab's "Sign-in required"), as an argv:
//!
//!   fojo-helper --data-dir <ticket's folder> verify --api <$S/api.json> [--auth <Net.Auth>]
//!
//! It subscribes on the intercom, answers each `join` event the way the
//! sidecar does (`sockcore::verdict`, the same code), and keeps the lease
//! alive. pd counts it as listening once a lease is live. pd stops it with
//! SIGTERM at disconnect and at game exit; it just leaves.
//!
//! The one thing it has that the sidecar does not is a network fetch: the
//! sidecar pins auth's key from a file an operator put there, this fetches
//! it from `<auth>/pubkey`. It has no revoked list - an operator's list
//! lives on an operator's box - so a pass is checked for auth's signature,
//! its dates and its proof, and that is all.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use ed25519_dalek::VerifyingKey;
use sockcore::intercom::Event;
use sockcore::pass::Revoked;
use sockcore::verdict::{self, Decision, JoinVerdict};
use tokio::sync::watch;

use crate::store::Store;

/// How long the first key fetch may hold up the subscription. pd says the
/// helper is not answering 15 s after it starts without a lease.
const FIRST_FETCH: Duration = Duration::from_secs(5);
/// How often to try again while there is no key.
const REFETCH_EVERY: Duration = Duration::from_secs(15);

/// What the decider has to check with: auth's key, or the reason there is
/// none, which is what a join is told.
type KeyState = Arc<RwLock<Result<VerifyingKey, String>>>;

pub async fn verify(store: &Store, api: PathBuf, auth: Option<String>) -> Result<()> {
    // what the last sign-in used, same as `login`
    let auth = auth
        .filter(|a| !a.trim().is_empty())
        .or(store.load_account().auth);
    tracing::info!(
        api = %api.display(),
        auth = auth.as_deref().unwrap_or("-"),
        "verify: starting"
    );

    let client = sockcore::http::with_env_ca_bundle(
        reqwest::Client::builder()
            .user_agent(concat!("fojo-helper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(10)),
    )?
    .build()?;

    let first = match &auth {
        None => Err("host has no sign-in service set".to_string()),
        Some(a) => match tokio::time::timeout(FIRST_FETCH, fetch_key(&client, a)).await {
            Ok(Ok(k)) => Ok(k),
            Ok(Err(e)) => {
                tracing::warn!(
                    "verify: auth key from {a}: {e:#}; joins are refused until it comes"
                );
                Err(unreachable_reason())
            }
            Err(_) => {
                tracing::warn!(
                    "verify: auth key from {a}: no answer in {FIRST_FETCH:?}; trying again"
                );
                Err(unreachable_reason())
            }
        },
    };
    match (&first, &auth) {
        (Ok(k), Some(a)) => tracing::info!(
            key = %sockcore::pass::key_text(k),
            "verify: auth key from {a}"
        ),
        (Err(why), None) => tracing::warn!("verify: no --auth and none remembered: {why}"),
        _ => {}
    }
    let missing = first.is_err();
    let key: KeyState = Arc::new(RwLock::new(first));

    let (stop_tx, stop_rx) = watch::channel(false);
    tokio::spawn(on_term(stop_tx));
    if let (true, Some(a)) = (missing, auth.clone()) {
        tokio::spawn(refetch(client, a, key.clone(), stop_rx.clone()));
    }

    verdict::run(api, decider(key), stop_rx).await;
    tracing::info!("verify: stopped");
    Ok(())
}

fn unreachable_reason() -> String {
    "host cannot reach its sign-in service".into()
}

/// `GET <auth>/pubkey`: the PEM every sidecar pins.
async fn fetch_key(client: &reqwest::Client, auth: &str) -> Result<VerifyingKey> {
    let url = format!("{}/pubkey", auth.trim_end_matches('/'));
    let pem = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?
        .error_for_status()
        .with_context(|| format!("fetching {url}"))?
        .text()
        .await?;
    sockcore::ticket::keys::verifying_from_pem(&pem)
        .map_err(|e| anyhow!("{url} is not a public key: {e:#}"))
}

/// Keep trying for the key until it comes or we are told to stop.
async fn refetch(
    client: reqwest::Client,
    auth: String,
    key: KeyState,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(REFETCH_EVERY) => {}
        }
        match fetch_key(&client, &auth).await {
            Ok(k) => {
                tracing::info!(key = %sockcore::pass::key_text(&k), "verify: auth key from {auth}");
                *key.write().unwrap_or_else(|e| e.into_inner()) = Ok(k);
                return;
            }
            Err(e) => tracing::warn!("verify: auth key: {e:#}"),
        }
    }
}

/// The sidecar's check when there is a key; a deny saying why when not.
fn decider(key: KeyState) -> impl FnMut(&Event) -> Option<JoinVerdict> {
    move |event| {
        let state = key.read().unwrap_or_else(|e| e.into_inner()).clone();
        match state {
            Ok(k) => verdict::decide(
                &sockcore::Wire::FOJO,
                event,
                &k,
                chrono::Utc::now(),
                Some(&Revoked::default()),
            ),
            Err(reason) => {
                if event.event != "join" {
                    return None;
                }
                let joinid = event.rest.get("joinid").and_then(|v| v.as_u64())?;
                Some(JoinVerdict {
                    joinid,
                    decision: Decision::Deny { reason },
                })
            }
        }
    }
}

/// SIGTERM (pd's disconnect and exit) and SIGINT (a terminal) end it.
async fn on_term(stop: watch::Sender<bool>) {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut term), Ok(mut int)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        tracing::warn!("verify: cannot listen for signals; the default ones still end it");
        return;
    };
    tokio::select! {
        _ = term.recv() => tracing::info!("verify: SIGTERM, leaving"),
        _ = int.recv() => tracing::info!("verify: SIGINT, leaving"),
    }
    let _ = stop.send(true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use sockcore::intercom::{Incoming, Intercom};
    use sockcore::pass::{self, Pass};
    use sockcore::ticket::keys;

    fn event(json: &str) -> Event {
        match Intercom::parse_incoming(json.as_bytes()).unwrap() {
            Incoming::Event(e) => e,
            _ => panic!("not an event"),
        }
    }

    #[test]
    fn with_a_key_it_says_what_the_sidecar_says() {
        let auth = keys::generate();
        let device = keys::generate();
        let (n, sid) = ([3u8; 32], [4u8; 32]);
        let s = Pass::new(
            "did:plc:abc",
            None,
            &device.verifying_key(),
            chrono::Duration::days(30),
        )
        .sign(&sockcore::Wire::FOJO, &auth);
        let token = pass::present(&sockcore::Wire::FOJO, &s, &device, &n, &sid);
        let e = event(&format!(
            r#"{{"event":"join","joinid":4,"name":"Jo","uuid":"u","ticket":"{token}","nonce":"{}","serverid":"{}"}}"#,
            pass::to_hex(&n),
            pass::to_hex(&sid)
        ));
        let mut d = decider(Arc::new(RwLock::new(Ok(auth.verifying_key()))));
        let v = d(&e).unwrap();
        assert_eq!(
            verdict::verdict_line(&v),
            "verdict 4 accept account:did:plc:abc"
        );
        // another server's challenge: the sidecar's deny, word for word
        let e2 = event(&format!(
            r#"{{"event":"join","joinid":5,"ticket":"{token}","nonce":"{}","serverid":"{}"}}"#,
            pass::to_hex(&n),
            pass::to_hex(&[9; 32])
        ));
        assert_eq!(
            verdict::verdict_line(&d(&e2).unwrap()),
            "verdict 5 deny pass proof does not match"
        );
    }

    #[test]
    fn without_a_key_joins_hear_why() {
        let mut d = decider(Arc::new(RwLock::new(Err(unreachable_reason()))));
        let v = d(&event(r#"{"event":"join","joinid":6,"ticket":"x"}"#)).unwrap();
        assert_eq!(
            verdict::verdict_line(&v),
            "verdict 6 deny host cannot reach its sign-in service"
        );
        assert!(d(&event(r#"{"event":"leave","joinid":6}"#)).is_none());
        assert!(d(&event(r#"{"event":"join"}"#)).is_none());
    }
}
