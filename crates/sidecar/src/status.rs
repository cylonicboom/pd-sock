//! status.json: what this instance looks like right now, for whoever
//! publishes the directory. Fed by the diary (who the captain is) and by
//! servers.json (the standing list we last applied).
//!
//! The state machine is plain data so it can be driven from CAPTAIN lines
//! in a test without a log file or a clock.

use std::io::Write;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sockcore::diary::CaptainLine;
use sockcore::principal::Principal;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Status {
    pub instance: String,
    /// The chair's account (a DID here), when it has one.
    pub captain: Option<String>,
    pub captain_name: Option<String>,
    pub captain_uuid: Option<String>,
    pub standing: Vec<Principal>,
    pub updated_at: DateTime<Utc>,
}

/// The in-memory state plus bookkeeping for "only write when changed".
#[derive(Debug, Clone)]
pub struct StatusState {
    status: Status,
    /// Set by any change since the last successful write.
    dirty: bool,
}

/// Verbs that seat a captain. Fields `uuid`, `name`, `account` are taken
/// when present.
const SEATING: &[&str] = &["elected", "appoint"];
/// Verbs that empty the chair.
const CLEARING: &[&str] = &["displaced", "none", "left"];

impl StatusState {
    pub fn new(instance: impl Into<String>) -> Self {
        Self {
            status: Status {
                instance: instance.into(),
                captain: None,
                captain_name: None,
                captain_uuid: None,
                standing: Vec::new(),
                updated_at: Utc::now(),
            },
            // the first write always happens, so a stale file from a
            // previous run never outlives the sidecar that replaced it
            dirty: true,
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    #[cfg(test)]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Feed one CAPTAIN line. Returns whether anything changed.
    pub fn apply_captain(&mut self, line: &CaptainLine) -> bool {
        let verb = line.verb.as_str();
        let (captain, name, uuid) = if SEATING.contains(&verb) {
            (
                line.get("account")
                    .map(strip_account_prefix)
                    .map(str::to_string),
                line.get("name").map(str::to_string),
                line.get("uuid").map(str::to_string),
            )
        } else if CLEARING.contains(&verb) {
            (None, None, None)
        } else {
            return false;
        };
        let changed = self.status.captain != captain
            || self.status.captain_name != name
            || self.status.captain_uuid != uuid;
        if changed {
            self.status.captain = captain;
            self.status.captain_name = name;
            self.status.captain_uuid = uuid;
            self.touch();
        }
        changed
    }

    /// Record the standing list we applied. Returns whether it changed.
    pub fn set_standing(&mut self, standing: Vec<Principal>) -> bool {
        if self.status.standing == standing {
            return false;
        }
        self.status.standing = standing;
        self.touch();
        true
    }

    fn touch(&mut self) {
        self.status.updated_at = Utc::now();
        self.dirty = true;
    }

    /// Write status.json atomically if anything changed since the last
    /// write. Returns whether a write happened.
    pub fn write_if_changed(&mut self, path: &Path) -> std::io::Result<bool> {
        if !self.dirty {
            return Ok(false);
        }
        let json = serde_json::to_string_pretty(&self.status).map_err(std::io::Error::other)?;
        write_atomic(path, &json)?;
        self.dirty = false;
        Ok(true)
    }
}

/// The diary may carry the account as a bare DID or as the principal
/// string pd compares (`account:did:…`); status.json wants the DID.
fn strip_account_prefix(s: &str) -> &str {
    s.strip_prefix("account:").unwrap_or(s)
}

/// Temp file in the same directory, then rename.
pub fn write_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("status"),
        std::process::id()
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(contents.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sockcore::diary::parse_line;

    fn line(s: &str) -> CaptainLine {
        parse_line(s).expect("captain line")
    }

    #[test]
    fn starts_empty_and_dirty() {
        let s = StatusState::new("baeddel");
        assert!(s.is_dirty());
        assert_eq!(s.status().instance, "baeddel");
        assert!(s.status().captain.is_none());
        assert!(s.status().standing.is_empty());
    }

    #[test]
    fn elected_then_cleared() {
        let mut s = StatusState::new("a");
        assert!(s.apply_captain(&line(
            "CAPTAIN elected uuid=018f name=myles yes=3 no=1 of=5"
        )));
        assert_eq!(s.status().captain_uuid.as_deref(), Some("018f"));
        assert_eq!(s.status().captain_name.as_deref(), Some("myles"));
        assert_eq!(s.status().captain, None);

        // same line again: nothing changes
        assert!(!s.apply_captain(&line(
            "CAPTAIN elected uuid=018f name=myles yes=3 no=1 of=5"
        )));

        assert!(s.apply_captain(&line("CAPTAIN displaced uuid=018f by=standing uuid=0190")));
        assert!(s.status().captain_uuid.is_none());
        assert!(s.status().captain_name.is_none());

        // clearing an empty chair is not a change
        assert!(!s.apply_captain(&line("CAPTAIN none by=console")));
    }

    #[test]
    fn appoint_with_account_strips_prefix() {
        let mut s = StatusState::new("a");
        assert!(s.apply_captain(&line(
            "[12:00:00] CAPTAIN appoint uuid=0190 name=cat account=account:did:plc:zzz by=standing"
        )));
        assert_eq!(s.status().captain.as_deref(), Some("did:plc:zzz"));
        let mut s2 = StatusState::new("a");
        s2.apply_captain(&line("CAPTAIN appoint uuid=0190 account=did:plc:zzz"));
        assert_eq!(s2.status().captain.as_deref(), Some("did:plc:zzz"));
        assert_eq!(s2.status().captain_name, None);
    }

    #[test]
    fn left_clears_and_kick_is_ignored() {
        let mut s = StatusState::new("a");
        s.apply_captain(&line("CAPTAIN elected uuid=1 name=x"));
        assert!(!s.apply_captain(&line("CAPTAIN kick by=1 target=2 reason=captain")));
        assert_eq!(s.status().captain_uuid.as_deref(), Some("1"));
        assert!(s.apply_captain(&line("CAPTAIN left uuid=1")));
        assert!(s.status().captain_uuid.is_none());
    }

    #[test]
    fn standing_change_is_tracked() {
        let mut s = StatusState::new("a");
        let v = vec![Principal::Account("did:plc:a".into())];
        assert!(s.set_standing(v.clone()));
        assert!(!s.set_standing(v));
        assert!(s.set_standing(vec![]));
    }

    #[test]
    fn write_only_when_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("deep").join("status.json");
        let mut s = StatusState::new("a");
        assert!(s.write_if_changed(&p).unwrap());
        assert!(!s.write_if_changed(&p).unwrap());
        s.apply_captain(&line("CAPTAIN elected uuid=1 name=x"));
        assert!(s.write_if_changed(&p).unwrap());
        let back: Status = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(back, *s.status());
        assert_eq!(back.captain_name.as_deref(), Some("x"));
        // no temp file left behind
        let leftovers: Vec<_> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
