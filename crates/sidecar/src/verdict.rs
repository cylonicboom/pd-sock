//! Verdicts: the sidecar's half. The check and the loop live in
//! `sockcore::verdict`, shared with `fojo-helper verify`; what is the
//! sidecar's own is the auth key it pins from config and the revoked list
//! it reads at each join.

use std::path::{Path, PathBuf};

use chrono::Utc;
use ed25519_dalek::VerifyingKey;
use sockcore::pass::Revoked;
use tokio::sync::watch;

/// The verdict loop, answering with `key` and the list in `revoked_file`.
pub async fn run(
    api_json: PathBuf,
    key: VerifyingKey,
    revoked_file: Option<PathBuf>,
    shutdown: watch::Receiver<bool>,
) {
    let decider = move |event: &sockcore::intercom::Event| {
        // the revoked list is read at the join it is needed for: it is a
        // few lines, joins are rare, and an edit takes effect at once
        let revoked = match &revoked_file {
            None => Ok(Revoked::default()),
            Some(p) => Revoked::load(p),
        };
        if let Err(e) = &revoked {
            tracing::warn!(
                "verdict: revoked list {} unreadable ({e}); passes are refused until it reads",
                revoked_file.as_deref().unwrap_or(Path::new("")).display()
            );
        }
        sockcore::verdict::decide(
            &sockcore::Wire::FOJO,
            event,
            &key,
            Utc::now(),
            revoked.as_ref().ok(),
        )
    };
    sockcore::verdict::run(api_json, decider, shutdown).await
}
