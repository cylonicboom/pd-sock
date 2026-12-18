//! Where the helper keeps things: `ticket.json`, `pass.json` and
//! `servers.json` in a per-user config dir. pd reads these files; nothing
//! else is shared.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sockcore::pass::{self, Pass};
use sockcore::ticket::Ticket;

pub const TICKET_FILE: &str = "ticket.json";
pub const PASS_FILE: &str = "pass.json";
pub const ACCOUNT_FILE: &str = "account.json";

/// What the last sign-in used: where auth is, and (for the browser flow)
/// the handle. Not a secret and not a credential - only so `login` can be
/// run again, by a person or by the game, without being told twice.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Account {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
}
pub const SERVERS_FILE: &str = "servers.json";

/// Default data dir: `ProjectDirs("institute", "baeddel", "fojo")`'s config dir.
pub fn default_dir() -> Result<PathBuf> {
    directories::ProjectDirs::from("institute", "baeddel", "fojo")
        .map(|d| d.config_dir().to_path_buf())
        .ok_or_else(|| anyhow!("no home directory; pass --data-dir"))
}

/// What `ticket.json` holds. `ticket` is the exact string pd gets handed;
/// the rest is decoded from it for display and so pd can read the expiry
/// without parsing the ticket itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedTicket {
    pub ticket: String,
    pub did: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    pub exp: DateTime<Utc>,
    pub saved_at: DateTime<Utc>,
}

impl SavedTicket {
    /// Build the record from a ticket string, decoding the payload without
    /// checking the signature (the helper has no auth key to check against).
    pub fn from_ticket(ticket: &str, handle: Option<String>) -> Result<Self> {
        let t = decode_unverified(ticket)?;
        Ok(Self {
            ticket: ticket.trim().to_string(),
            did: t.did,
            handle: handle.or(t.handle),
            exp: t.exp,
            saved_at: Utc::now(),
        })
    }
}

/// What `pass.json` holds: the pass and the device key it is bound to.
///
/// THE ONE FILE HERE THAT IS A SECRET. `key` is the device key's private
/// half; with it and the pass, anyone is this player until the pass runs
/// out or the key is revoked. It is written 0600, never printed, never
/// sent anywhere: pd reads it from this file and signs with it at a join.
/// The pass itself is not secret (it crosses the game wire in the clear).
///
/// pd reads this without a JSON parser: it looks for `"pass":"`, `"key":"`
/// and `"exp_unix":`. Keep those three flat, top-level and plain.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedPass {
    pub version: u32,
    pub pass: String,
    /// The device key's 32-byte seed, 64 hex characters.
    pub key: String,
    pub did: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    pub exp: DateTime<Utc>,
    /// `exp` as seconds since the epoch, so pd can compare it to its clock.
    pub exp_unix: i64,
    pub saved_at: DateTime<Utc>,
}

// by hand, so the key cannot end up in a log line or an error message
impl std::fmt::Debug for SavedPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedPass")
            .field("did", &self.did)
            .field("exp", &self.exp)
            .field("key", &"<device key>")
            .finish()
    }
}

impl SavedPass {
    /// Pair a pass with the device key that asked for it. Refuses a pass
    /// that names another key (it would never prove anything from here) or
    /// another account than the ticket that came back with it.
    pub fn new(
        pass_str: &str,
        device: &ed25519_dalek::SigningKey,
        expect_did: &str,
        handle: Option<String>,
    ) -> Result<Self> {
        let p =
            Pass::decode_unverified(&sockcore::Wire::FOJO, pass_str).map_err(|e| anyhow!("{e}"))?;
        if p.key != pass::key_text(&device.verifying_key()) {
            return Err(anyhow!("the pass is for another device key"));
        }
        if p.did != expect_did {
            return Err(anyhow!("the pass is for another account than the ticket"));
        }
        Ok(Self {
            version: 1,
            pass: pass_str.trim().to_string(),
            key: pass::to_hex(&device.to_bytes()),
            did: p.did,
            handle: handle.or(p.handle),
            exp: p.exp,
            exp_unix: p.exp.timestamp(),
            saved_at: Utc::now(),
        })
    }

    /// The device key back out of the file.
    pub fn device_key(&self) -> Result<ed25519_dalek::SigningKey> {
        let seed = pass::hex32(&self.key).ok_or_else(|| anyhow!("pass.json: key is not 64 hex"))?;
        Ok(ed25519_dalek::SigningKey::from_bytes(&seed))
    }

    /// The device key's public half as text: what goes on a revoked list.
    pub fn public_key_text(&self) -> Result<String> {
        Ok(pass::key_text(&self.device_key()?.verifying_key()))
    }
}

/// Decode a `fojo1.<payload>.<sig>` ticket's payload. The signature is
/// not checked: whatever this returns is unverified and must be labelled so.
pub fn decode_unverified(s: &str) -> Result<Ticket> {
    Ticket::decode_unverified(&sockcore::Wire::FOJO, s).map_err(|e| anyhow!("{e}"))
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn ticket_path(&self) -> PathBuf {
        self.dir.join(TICKET_FILE)
    }

    /// The remembered sign-in address and handle; empty when there is none
    /// or the file does not read.
    pub fn load_account(&self) -> Account {
        std::fs::read(self.dir.join(ACCOUNT_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Best effort: a sign-in that worked is not undone by this failing.
    pub fn save_account(&self, a: &Account) {
        if let Ok(json) = serde_json::to_vec_pretty(a) {
            let _ = write_atomic(&self.dir.join(ACCOUNT_FILE), &json, false);
        }
    }

    pub fn pass_path(&self) -> PathBuf {
        self.dir.join(PASS_FILE)
    }

    pub fn save_pass(&self, p: &SavedPass) -> Result<()> {
        let json = serde_json::to_vec_pretty(p)?;
        write_atomic(&self.pass_path(), &json, true)
    }

    pub fn load_pass(&self) -> Result<Option<SavedPass>> {
        let p = self.pass_path();
        match std::fs::read(&p) {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes)
                    // not with_context(serde's error): it can quote the line it choked on
                    .map_err(|_| anyhow!("{} is not a pass file", p.display()))?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
        }
    }

    /// Remove the pass and the device key with it. Returns whether there was one.
    pub fn remove_pass(&self) -> Result<bool> {
        match std::fs::remove_file(self.pass_path()) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// The device key for a sign-in: the one already in pass.json, so a
    /// renewal keeps the key (and a revoked key stays revoked until
    /// `logout`), else a new one.
    pub fn device_key(&self) -> ed25519_dalek::SigningKey {
        match self.load_pass() {
            Ok(Some(p)) => p
                .device_key()
                .unwrap_or_else(|_| sockcore::ticket::keys::generate()),
            _ => sockcore::ticket::keys::generate(),
        }
    }

    pub fn servers_path(&self) -> PathBuf {
        self.dir.join(SERVERS_FILE)
    }

    pub fn save_ticket(&self, t: &SavedTicket) -> Result<()> {
        let json = serde_json::to_vec_pretty(t)?;
        write_atomic(&self.ticket_path(), &json, true)
    }

    pub fn load_ticket(&self) -> Result<Option<SavedTicket>> {
        let p = self.ticket_path();
        match std::fs::read(&p) {
            Ok(bytes) => {
                Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
                    format!("{} is not a ticket file", p.display())
                })?))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
        }
    }

    /// Remove the ticket. Returns whether there was one.
    pub fn remove_ticket(&self) -> Result<bool> {
        match std::fs::remove_file(self.ticket_path()) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}

/// Write `bytes` to `path` via a temp file in the same dir and a rename, so
/// a reader (pd) never sees a half-written file. `private` sets 0600 on unix.
pub fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent dir", path.display()))?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        use std::io::Write;
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("renaming into {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    /// A signed ticket made the way auth would make it, so the helper's
    /// unverified decode is exercised on the real encoding.
    fn sample_ticket(handle: Option<&str>) -> (String, Ticket) {
        let key = sockcore::ticket::keys::generate();
        let t = Ticket::new(
            "did:plc:abc",
            handle.map(str::to_string),
            Duration::minutes(10),
        );
        (t.sign(&sockcore::Wire::FOJO, &key), t)
    }

    #[test]
    fn decode_unverified_reads_payload() {
        let (s, t) = sample_ticket(Some("someone.test"));
        assert_eq!(decode_unverified(&s).unwrap(), t);
        assert!(decode_unverified("fojo0.x.y").is_err());
        assert!(decode_unverified("nope").is_err());
    }

    #[test]
    fn pass_file_roundtrip_and_refusals() {
        use sockcore::ticket::keys;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        assert!(store.load_pass().unwrap().is_none());

        let auth = keys::generate();
        let device = store.device_key();
        let pass_str = Pass::new(
            "did:plc:abc",
            Some("someone.test".into()),
            &device.verifying_key(),
            Duration::days(30),
        )
        .sign(&sockcore::Wire::FOJO, &auth);

        // another key's pass, another account's pass
        let other = keys::generate();
        assert!(SavedPass::new(&pass_str, &other, "did:plc:abc", None).is_err());
        assert!(SavedPass::new(&pass_str, &device, "did:plc:else", None).is_err());
        assert!(SavedPass::new("fojo1.a.b", &device, "did:plc:abc", None).is_err());

        let saved = SavedPass::new(&pass_str, &device, "did:plc:abc", None).unwrap();
        assert_eq!(saved.exp_unix, saved.exp.timestamp());
        assert_eq!(saved.handle.as_deref(), Some("someone.test"));
        assert!(!format!("{saved:?}").contains(&saved.key));
        store.save_pass(&saved).unwrap();

        // the three things pd scans for are flat and plain
        let text = std::fs::read_to_string(store.pass_path()).unwrap();
        assert!(text.contains(&format!("\"pass\": \"{pass_str}\"")));
        assert!(text.contains(&format!("\"key\": \"{}\"", saved.key)));
        assert!(text.contains(&format!("\"exp_unix\": {}", saved.exp_unix)));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.pass_path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // signing in again keeps the key; what it signs verifies as the pass's key
        let again = store.device_key();
        assert_eq!(again.to_bytes(), device.to_bytes());
        let back = store.load_pass().unwrap().unwrap();
        assert_eq!(back, saved);
        let (n, s) = ([1u8; 32], [2u8; 32]);
        let token = pass::present(
            &sockcore::Wire::FOJO,
            &back.pass,
            &back.device_key().unwrap(),
            &n,
            &s,
        );
        pass::verify_presented(
            &sockcore::Wire::FOJO,
            &token,
            &auth.verifying_key(),
            Utc::now(),
            Duration::zero(),
            &n,
            &s,
            &pass::Revoked::default(),
        )
        .unwrap();
        assert_eq!(
            back.public_key_text().unwrap(),
            pass::key_text(&device.verifying_key())
        );

        // logout takes the key with it: the next sign-in is a new device
        assert!(store.remove_pass().unwrap());
        assert!(!store.remove_pass().unwrap());
        assert_ne!(store.device_key().to_bytes(), device.to_bytes());
    }

    #[test]
    fn account_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        assert_eq!(store.load_account(), Account::default());
        let a = Account {
            auth: Some("https://auth.example.org".into()),
            handle: None,
        };
        store.save_account(&a);
        assert_eq!(store.load_account(), a);
        std::fs::write(dir.path().join(ACCOUNT_FILE), "junk").unwrap();
        assert_eq!(store.load_account(), Account::default());
    }

    #[test]
    fn ticket_file_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("nested"));
        assert!(store.load_ticket().unwrap().is_none());

        let (s, t) = sample_ticket(None);
        let saved = SavedTicket::from_ticket(&s, Some("cli.handle".into())).unwrap();
        assert_eq!(saved.did, t.did);
        assert_eq!(saved.exp, t.exp);
        assert_eq!(saved.handle.as_deref(), Some("cli.handle"));
        store.save_ticket(&saved).unwrap();

        let back = store.load_ticket().unwrap().unwrap();
        assert_eq!(back, saved);
        assert!(!dir.path().join("nested").join(".ticket.json.tmp").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.ticket_path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        assert!(store.remove_ticket().unwrap());
        assert!(!store.remove_ticket().unwrap());
        assert!(store.load_ticket().unwrap().is_none());
    }
}
