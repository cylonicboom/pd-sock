//! `servers.json`: the directory the operator publishes.
//!
//! v1 of the atproto tier keeps this as a plain file on the operator's
//! site. The shape mirrors the `<nsid>.server` record it will become once
//! community servers list themselves, so moving it into a repo later is a
//! transport change, not a schema change.

use serde::{Deserialize, Serialize};

use crate::principal::Principal;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ServersFile {
    /// Schema version of this file. Bump on an incompatible change.
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub servers: Vec<ServerEntry>,
}

fn default_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerEntry {
    /// Instance name. The sidecar finds its own entry by this.
    pub name: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// `NET_PROTOCOL_VER` the instance runs, so a browser can filter.
    /// Comparable only between servers and players of the same `client`.
    #[serde(default)]
    pub proto: u32,
    /// Which game: "pd", "ge". From the open base record
    /// (institute.baeddel.net.server); absent in an operator's own file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// Which port or fork: "fojo", "kai", "dabs", "midas", "pdz".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// The standing captains. `account:` or `pk:` only; `uuid:` entries are
    /// dropped at load with a warning, never written to the standing file.
    #[serde(default)]
    pub standing: Vec<Principal>,
    /// Current chair, maintained by the sidecar from the diary. A DID when
    /// the chair has an account, else `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captain: Option<String>,
    /// In-game name of the chair when it has no account to point at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captain_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The operator's account, when the entry came from a record (the
    /// discovery bot adds it). With `name` it identifies the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub did: Option<String>,
    /// `at://` address of the server record the entry came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// When the server last said it was alive. Nothing writes this yet; it
    /// is where a heartbeat lands once there is one. Untrusted, so a value
    /// that is not a time reads as absent instead of failing the file.
    #[serde(
        default,
        deserialize_with = "lenient_time",
        skip_serializing_if = "Option::is_none"
    )]
    pub beat_at: Option<chrono::DateTime<chrono::Utc>>,
    /// What the last beat said: "up", or "down" for a clean stop. Kept as
    /// the string it arrived as; only "up" (or absent) counts as up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beat_state: Option<String>,
    /// Which build the server runs, from its institute.baeddel.net.build
    /// record (fojo-only for now). Untrusted like the beat: a value the
    /// lexicon does not allow reads as absent instead of failing the file.
    /// The release bundle id, 64 lowercase hex.
    #[serde(
        default,
        deserialize_with = "lenient_hash",
        skip_serializing_if = "Option::is_none"
    )]
    pub build: Option<String>,
    /// Tag or commit, for people; nothing compares it.
    #[serde(
        default,
        deserialize_with = "lenient_label",
        skip_serializing_if = "Option::is_none"
    )]
    pub build_label: Option<String>,
    /// "stable", "test" or "unpublished".
    #[serde(
        default,
        deserialize_with = "lenient_channel",
        skip_serializing_if = "Option::is_none"
    )]
    pub channel: Option<String>,
    /// The ordered mod set id, 64 lowercase hex.
    #[serde(
        default,
        deserialize_with = "lenient_hash",
        skip_serializing_if = "Option::is_none"
    )]
    pub modset: Option<String>,
    /// When the build record was last written.
    #[serde(
        default,
        deserialize_with = "lenient_time",
        skip_serializing_if = "Option::is_none"
    )]
    pub build_updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// The longest `build_label` kept, in characters (the lexicon's maxLength).
pub const BUILD_LABEL_MAX: usize = 64;

fn lenient_str<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| v.as_str().map(str::to_owned)))
}

fn lenient_hash<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(lenient_str(d)?.filter(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }))
}

fn lenient_channel<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(lenient_str(d)?.filter(|s| matches!(s.as_str(), "stable" | "test" | "unpublished")))
}

fn lenient_label<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(lenient_str(d)?
        .map(|s| {
            s.chars()
                .filter(|c| !c.is_control())
                .take(BUILD_LABEL_MAX)
                .collect::<String>()
        })
        .filter(|s| !s.trim().is_empty()))
}

fn lenient_time<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<chrono::DateTime<chrono::Utc>>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.as_ref()
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&chrono::Utc)))
}

fn default_port() -> u16 {
    crate::NET_DEFAULT_PORT
}

impl ServersFile {
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    pub fn find(&self, name: &str) -> Option<&ServerEntry> {
        self.servers.iter().find(|s| s.name == name)
    }

    pub fn find_mut(&mut self, name: &str) -> Option<&mut ServerEntry> {
        self.servers.iter_mut().find(|s| s.name == name)
    }
}

impl ServerEntry {
    /// The standing list this entry allows, with `uuid:` entries filtered
    /// out. Returns the dropped ones too so the caller can log them.
    pub fn standing_allowed(&self) -> (Vec<Principal>, Vec<Principal>) {
        self.standing
            .iter()
            .cloned()
            .partition(|p| p.allowed_standing())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal() {
        let f =
            ServersFile::parse(r#"{"servers":[{"name":"baeddel","host":"baeddel.institute"}]}"#)
                .unwrap();
        assert_eq!(f.version, 1);
        let s = f.find("baeddel").unwrap();
        assert_eq!(s.port, 27100);
        assert!(s.standing.is_empty());
    }

    #[test]
    fn filters_uuid_from_standing() {
        let f = ServersFile::parse(
            r#"{"servers":[{"name":"a","host":"h","standing":["account:did:plc:x","uuid:018f","pk:AAAA"]}]}"#,
        )
        .unwrap();
        let (ok, dropped) = f.find("a").unwrap().standing_allowed();
        assert_eq!(ok.len(), 2);
        assert_eq!(dropped, vec![Principal::Uuid("018f".into())]);
    }

    #[test]
    fn parses_discovered() {
        // what lan/discovery.mjs writes: the same entries plus bookkeeping
        // this crate does not read, at the top and in each entry
        let f = ServersFile::parse(
            r#"{"version":1,"generated_at":"2026-12-03T20:38:39.515Z","collections":["institute.baeddel.net.server","institute.baeddel.net.captains"],"servers":[{"name":"lan-team","host":"lobby.fojo.lan","port":27100,"game":"pd","client":"fojo","proto":96,"updated_at":"2026-12-03T20:37:39.273Z","standing":["account:did:plc:x"],"captains_updated_at":"2026-12-03T20:37:39.273Z","did":"did:plc:y","uri":"at://did:plc:y/institute.baeddel.net.server/lan-team","seen_at":"2026-12-03T20:38:39.213Z"}]}"#,
        )
        .unwrap();
        let s = f.find("lan-team").unwrap();
        assert_eq!((s.port, s.proto), (27100, 96));
        assert_eq!(
            (s.game.as_deref(), s.client.as_deref()),
            (Some("pd"), Some("fojo"))
        );
        assert_eq!(s.standing_allowed().0.len(), 1);
        assert!(s.updated_at.is_some());
        assert_eq!(s.did.as_deref(), Some("did:plc:y"));
        assert!(s.uri.as_deref().unwrap().ends_with("/lan-team"));
        assert!(s.beat_at.is_none());
    }

    #[test]
    fn a_beat_that_is_not_a_time_reads_as_absent() {
        for bad in [r#""yesterday""#, "12", "null", r#"{"a":1}"#] {
            let j = format!(r#"{{"servers":[{{"name":"a","host":"h","beat_at":{bad}}}]}}"#);
            let f = ServersFile::parse(&j).unwrap();
            assert!(f.find("a").unwrap().beat_at.is_none(), "{bad}");
        }
        let f = ServersFile::parse(
            r#"{"servers":[{"name":"a","host":"h","beat_at":"2026-12-07T12:00:00+01:00","beat_state":"up"}]}"#,
        )
        .unwrap();
        let s = f.find("a").unwrap();
        assert_eq!(s.beat_at.unwrap().to_rfc3339(), "2026-12-07T11:00:00+00:00");
        assert_eq!(s.beat_state.as_deref(), Some("up"));
    }

    #[test]
    fn roundtrip_omits_empty_optionals() {
        let f = ServersFile {
            version: 1,
            servers: vec![ServerEntry {
                name: "a".into(),
                host: "h".into(),
                port: 27100,
                proto: 93,
                game: None,
                client: None,
                standing: vec![],
                captain: None,
                captain_name: None,
                updated_at: None,
                did: None,
                uri: None,
                beat_at: None,
                beat_state: None,
                build: None,
                build_label: None,
                channel: None,
                modset: None,
                build_updated_at: None,
            }],
        };
        let j = serde_json::to_string(&f).unwrap();
        assert!(!j.contains("captain"));
        assert!(!j.contains("build") && !j.contains("modset") && !j.contains("channel"));
        assert_eq!(ServersFile::parse(&j).unwrap(), f);
    }

    const H: &str = "93ef275f90bb97927e040a61213fcc12e647cc00e66a62939252050f86454b8c";

    #[test]
    fn an_entry_says_which_build() {
        // what lan/discovery.mjs writes once a build record sits beside the server record
        let j = format!(
            r#"{{"servers":[{{"name":"a","host":"h","proto":105,"build":"{b}","build_label":"v0.4.0","channel":"stable","modset":"{H}","build_updated_at":"2026-12-17T22:00:00.000Z"}}]}}"#,
            b = H.replace('9', "0")
        );
        let f = ServersFile::parse(&j).unwrap();
        let s = f.find("a").unwrap();
        assert_eq!(s.build.as_deref(), Some(H.replace('9', "0").as_str()));
        assert_eq!(s.build_label.as_deref(), Some("v0.4.0"));
        assert_eq!(s.channel.as_deref(), Some("stable"));
        assert_eq!(s.modset.as_deref(), Some(H));
        assert!(s.build_updated_at.is_some());
        // and it writes back the same
        assert_eq!(
            ServersFile::parse(&serde_json::to_string(&f).unwrap()).unwrap(),
            f
        );
    }

    #[test]
    fn an_entry_without_a_build_still_parses() {
        let f = ServersFile::parse(r#"{"servers":[{"name":"a","host":"h","proto":98}]}"#).unwrap();
        let s = f.find("a").unwrap();
        assert!(s.build.is_none() && s.build_label.is_none() && s.channel.is_none());
        assert!(s.modset.is_none() && s.build_updated_at.is_none());
    }

    #[test]
    fn a_bad_build_value_reads_as_absent() {
        let upper = H.to_ascii_uppercase();
        for (k, v) in [
            ("build", format!(r#""{upper}""#)),
            ("build", r#""abc""#.to_owned()),
            ("build", "12".to_owned()),
            ("modset", r#"{"a":1}"#.to_owned()),
            ("channel", r#""nightly""#.to_owned()),
            ("build_label", r#""\n\t""#.to_owned()),
            ("build_updated_at", r#""soon""#.to_owned()),
        ] {
            let j = format!(r#"{{"servers":[{{"name":"a","host":"h","{k}":{v}}}]}}"#);
            let f = ServersFile::parse(&j).unwrap_or_else(|e| panic!("{k}={v}: {e}"));
            let s = f.find("a").unwrap();
            assert!(
                s.build.is_none()
                    && s.modset.is_none()
                    && s.channel.is_none()
                    && s.build_label.is_none()
                    && s.build_updated_at.is_none(),
                "{k}={v}"
            );
        }
        let long = "x".repeat(200);
        let j = format!(r#"{{"servers":[{{"name":"a","host":"h","build_label":"v1\n{long}"}}]}}"#);
        let l = ServersFile::parse(&j).unwrap().servers[0]
            .build_label
            .clone()
            .unwrap();
        assert_eq!(l.chars().count(), BUILD_LABEL_MAX);
        assert!(!l.contains('\n'));
    }
}
