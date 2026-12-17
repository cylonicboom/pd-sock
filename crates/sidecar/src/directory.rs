//! The directory: fetch servers.json, find our entry, and turn it into
//! the standing file pd reads.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use sockcore::principal::Principal;
use sockcore::servers::ServersFile;

use crate::config::source_is_url;

/// What our servers.json entry says the standing file should hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    /// `account:` / `pk:` entries, in file order.
    pub standing: Vec<Principal>,
    /// `uuid:` entries the operator listed and we refuse.
    pub dropped: Vec<Principal>,
}

/// `None` when servers.json has no entry for `instance`. That is not an
/// empty standing list: an operator who wants no standing captains writes
/// `"standing": []`, and a typo in the instance name must not wipe the
/// file.
pub fn derive(file: &ServersFile, instance: &str) -> Option<Derived> {
    let entry = file.find(instance)?;
    let (standing, dropped) = entry.standing_allowed();
    Some(Derived { standing, dropped })
}

/// Fetch servers.json from a URL or a local path.
pub async fn fetch(client: &reqwest::Client, source: &str) -> anyhow::Result<ServersFile> {
    let text = if source_is_url(source) {
        client
            .get(source)
            .send()
            .await
            .with_context(|| format!("GET {source}"))?
            .error_for_status()
            .with_context(|| format!("GET {source}"))?
            .text()
            .await
            .with_context(|| format!("reading body of {source}"))?
    } else {
        tokio::fs::read_to_string(Path::new(source))
            .await
            .with_context(|| format!("reading {source}"))?
    };
    ServersFile::parse(&text).with_context(|| format!("parsing {source}"))
}

pub fn http_client() -> anyhow::Result<reqwest::Client> {
    let b = reqwest::Client::builder()
        .user_agent(concat!("fojo-sidecar/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20));
    Ok(sockcore::http::with_env_ca_bundle(b)?.build()?)
}

/// Fetch failures back off: double the wait each time, capped at ten
/// polls, never below one poll.
pub fn backoff(poll: Duration, failures: u32) -> Duration {
    let cap = poll.saturating_mul(10);
    let mult = 1u32 << failures.min(4);
    poll.saturating_mul(mult).min(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{"servers":[
        {"name":"a","host":"h","standing":["pk:AAAA","uuid:018f","account:did:plc:x"]},
        {"name":"b","host":"h"}
    ]}"#;

    #[test]
    fn derives_and_drops_uuid() {
        let f = ServersFile::parse(FILE).unwrap();
        let d = derive(&f, "a").unwrap();
        assert_eq!(
            d.standing,
            vec![
                Principal::Pk("AAAA".into()),
                Principal::Account("did:plc:x".into())
            ]
        );
        assert_eq!(d.dropped, vec![Principal::Uuid("018f".into())]);
        let rendered = sockcore::standing::render(&d.standing);
        assert!(rendered.contains("pk:AAAA\n"));
        assert!(!rendered.contains("uuid:"));
    }

    #[test]
    fn empty_entry_is_empty_list_not_missing() {
        let f = ServersFile::parse(FILE).unwrap();
        let d = derive(&f, "b").unwrap();
        assert!(d.standing.is_empty());
        assert!(d.dropped.is_empty());
    }

    #[test]
    fn missing_entry_is_none() {
        let f = ServersFile::parse(FILE).unwrap();
        assert!(derive(&f, "c").is_none());
    }

    #[tokio::test]
    async fn fetches_local_path() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("servers.json");
        std::fs::write(&p, FILE).unwrap();
        let client = http_client().unwrap();
        let f = fetch(&client, p.to_str().unwrap()).await.unwrap();
        assert_eq!(f.servers.len(), 2);
        assert!(
            fetch(&client, dir.path().join("nope.json").to_str().unwrap())
                .await
                .is_err()
        );
    }

    #[test]
    fn backoff_grows_and_caps() {
        let p = Duration::from_secs(60);
        assert_eq!(backoff(p, 0), Duration::from_secs(60));
        assert_eq!(backoff(p, 1), Duration::from_secs(120));
        assert_eq!(backoff(p, 3), Duration::from_secs(480));
        assert_eq!(backoff(p, 4), Duration::from_secs(600));
        assert_eq!(backoff(p, 40), Duration::from_secs(600));
    }
}
