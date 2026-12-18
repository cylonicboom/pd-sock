//! Sign-in passes: the long-lived half of sign-in.
//!
//! A ticket (`crate::ticket`) lasts ten minutes and is a bearer string:
//! whoever holds a copy is that player until it runs out. That is fine for
//! ten minutes and wrong for a month, so the thing that lasts a month is
//! not a bearer string. At sign-in the helper makes a key pair that never
//! leaves the player's machine (the device key) and auth signs a pass that
//! names the DID *and that key's public half*. A pass alone opens nothing;
//! it goes over the game wire in the clear and may be copied freely.
//!
//! To join, pd signs the server's own challenge (the nonce and server id
//! of `SVC_CHALLENGE`) with the device key and sends pass + proof where a
//! ticket would go. The sidecar checks, offline:
//!   1. auth signed the pass, and it has not run out;
//!   2. the pass's key is not on the revoked list;
//!   3. the proof is that key's signature over this server's challenge.
//!
//! A capture of the join replays nowhere: another join gets another nonce,
//! another server has another id.
//!
//! Encodings
//!   pass:      `<pass>.<base64url(json payload)>.<base64url(auth sig)>`
//!   presented: `<pass>~<base64url(proof sig)>`
//!   proof sig: ed25519(device key, <proof tag>\0 || nonce[32] || serverid[32] || pass bytes)
//! `<pass>` and `<proof tag>` are the deployment's ([`Wire`]; fojo's are
//! `fojop1` and `fojo-pass-proof-v1`).
//! The version tag is signed (prefixed to the payload) as in tickets, and
//! the proof's tag keeps a device key from being talked into signing
//! anything that is not a join.

use std::collections::HashSet;
use std::path::Path;

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::wire::Wire;
/// What separates the pass from its proof in a presented token. Not a
/// base64url character and not a '.', so the split is unambiguous.
pub const PROOF_SEP: char = '~';

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pass {
    /// The account. A DID in this deployment; opaque past the seam.
    pub did: String,
    /// Handle at issue time, for display only. Never a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// The device key's public half, base64url of its 32 bytes. This is
    /// also the pass's name on the revoked list.
    pub key: String,
    pub iat: DateTime<Utc>,
    pub exp: DateTime<Utc>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PassError {
    #[error("malformed pass")]
    Malformed,
    #[error("unsupported pass version {0:?}")]
    Version(String),
    #[error("bad signature")]
    Signature,
    #[error("pass expired at {0}")]
    Expired(DateTime<Utc>),
    #[error("pass not valid until {0}")]
    NotYet(DateTime<Utc>),
    #[error("pass revoked")]
    Revoked,
    #[error("no proof with the pass")]
    NoProof,
    #[error("proof does not match this join")]
    Proof,
}

fn signed_bytes(wire: &Wire, payload_b64: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(wire.pass().len() + 1 + payload_b64.len());
    v.extend_from_slice(wire.pass().as_bytes());
    v.push(b'.');
    v.extend_from_slice(payload_b64.as_bytes());
    v
}

/// The bytes a device key signs to answer one server's challenge.
pub fn proof_bytes(wire: &Wire, nonce: &[u8; 32], serverid: &[u8; 32], pass: &str) -> Vec<u8> {
    let tag = wire.proof_tag_bytes();
    let mut v = Vec::with_capacity(tag.len() + 64 + pass.len());
    v.extend_from_slice(&tag);
    v.extend_from_slice(nonce);
    v.extend_from_slice(serverid);
    v.extend_from_slice(pass.as_bytes());
    v
}

/// base64url of a public key: how a device key is written everywhere.
pub fn key_text(key: &VerifyingKey) -> String {
    B64.encode(key.as_bytes())
}

/// Parse a device public key as it arrives from outside (a query string).
pub fn key_from_text(s: &str) -> Result<VerifyingKey, PassError> {
    let bytes = B64.decode(s.trim()).map_err(|_| PassError::Malformed)?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| PassError::Malformed)?;
    VerifyingKey::from_bytes(&arr).map_err(|_| PassError::Malformed)
}

/// Is this string a pass (alone or presented with a proof)? Tickets and
/// passes share one field on the wire; the version tag tells them apart.
pub fn looks_like_pass(wire: &Wire, s: &str) -> bool {
    s.trim_start()
        .strip_prefix(wire.pass())
        .is_some_and(|rest| rest.starts_with('.'))
}

impl Pass {
    pub fn new(
        did: impl Into<String>,
        handle: Option<String>,
        device: &VerifyingKey,
        ttl: Duration,
    ) -> Self {
        let now = Utc::now();
        Self {
            did: did.into(),
            handle,
            key: key_text(device),
            iat: now,
            exp: now + ttl,
        }
    }

    /// auth's signature. The only thing that makes a pass.
    pub fn sign(&self, wire: &Wire, auth: &SigningKey) -> String {
        let payload = B64.encode(serde_json::to_vec(self).expect("pass serialises"));
        let sig = auth.sign(&signed_bytes(wire, &payload));
        format!("{}.{payload}.{}", wire.pass(), B64.encode(sig.to_bytes()))
    }

    fn split(s: &str) -> Result<(&str, &str, &str), PassError> {
        let mut parts = s.split('.');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(v), Some(p), Some(sig), None) => Ok((v, p, sig)),
            _ => Err(PassError::Malformed),
        }
    }

    /// Decode the payload WITHOUT verifying anything. For display on the
    /// machine that holds the pass. Never use the result to grant anything.
    pub fn decode_unverified(wire: &Wire, s: &str) -> Result<Self, PassError> {
        let pass = s.trim().split(PROOF_SEP).next().unwrap_or("");
        let (ver, payload, _) = Self::split(pass)?;
        if ver != wire.pass() {
            return Err(PassError::Version(ver.to_string()));
        }
        let json = B64.decode(payload).map_err(|_| PassError::Malformed)?;
        serde_json::from_slice(&json).map_err(|_| PassError::Malformed)
    }

    /// Check auth's signature and the clock on a bare pass. This says the
    /// pass is real; it does NOT say the presenter is its owner. Use
    /// [`verify_presented`] to admit anyone.
    pub fn verify(
        wire: &Wire,
        pass: &str,
        auth: &VerifyingKey,
        now: DateTime<Utc>,
        skew: Duration,
    ) -> Result<Self, PassError> {
        let (ver, payload, sig) = Self::split(pass)?;
        if ver != wire.pass() {
            return Err(PassError::Version(ver.to_string()));
        }
        let sig_bytes = B64.decode(sig).map_err(|_| PassError::Malformed)?;
        let sig = Signature::from_slice(&sig_bytes).map_err(|_| PassError::Malformed)?;
        auth.verify(&signed_bytes(wire, payload), &sig)
            .map_err(|_| PassError::Signature)?;
        let json = B64.decode(payload).map_err(|_| PassError::Malformed)?;
        let p: Pass = serde_json::from_slice(&json).map_err(|_| PassError::Malformed)?;
        if now > p.exp {
            return Err(PassError::Expired(p.exp));
        }
        if p.iat > now + skew {
            return Err(PassError::NotYet(p.iat));
        }
        Ok(p)
    }
}

/// What the player's machine does at a join: pass + proof for one
/// challenge. pd does this in C (monocypher); this is the same thing for
/// the helper's own checks and for tests.
pub fn present(
    wire: &Wire,
    pass: &str,
    device: &SigningKey,
    nonce: &[u8; 32],
    serverid: &[u8; 32],
) -> String {
    let pass = pass.trim();
    let sig = device.sign(&proof_bytes(wire, nonce, serverid, pass));
    format!("{pass}{PROOF_SEP}{}", B64.encode(sig.to_bytes()))
}

/// Admit a presented pass: auth signed it, it is in date, its key is not
/// revoked, and the proof is that key's signature over THIS challenge.
#[allow(clippy::too_many_arguments)]
pub fn verify_presented(
    wire: &Wire,
    token: &str,
    auth: &VerifyingKey,
    now: DateTime<Utc>,
    skew: Duration,
    nonce: &[u8; 32],
    serverid: &[u8; 32],
    revoked: &Revoked,
) -> Result<Pass, PassError> {
    let token = token.trim();
    let (pass, proof) = match token.split_once(PROOF_SEP) {
        Some((p, s)) if !s.is_empty() => (p, s),
        _ => {
            // still say what is wrong with the pass itself first, so a
            // forged or expired one is not reported as "no proof"
            Pass::verify(wire, token.trim_end_matches(PROOF_SEP), auth, now, skew)?;
            return Err(PassError::NoProof);
        }
    };
    let p = Pass::verify(wire, pass, auth, now, skew)?;
    if revoked.has(&p.key) {
        return Err(PassError::Revoked);
    }
    let device = key_from_text(&p.key)?;
    let sig_bytes = B64.decode(proof).map_err(|_| PassError::Proof)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| PassError::Proof)?;
    device
        .verify(&proof_bytes(wire, nonce, serverid, pass), &sig)
        .map_err(|_| PassError::Proof)?;
    Ok(p)
}

/// The revoked list: device keys whose passes are no longer honoured, one
/// per line, as `fojo-helper pass` prints them. `#` starts a comment; a
/// leading `key:` is allowed. A pass is revoked by its key, so signing in
/// again on that machine after `fojo-helper logout` (which makes a new
/// key) gets a pass that works.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revoked {
    keys: HashSet<String>,
}

impl Revoked {
    pub fn parse(text: &str) -> Self {
        let keys = text
            .lines()
            .map(|l| l.split('#').next().unwrap_or("").trim())
            .map(|l| l.strip_prefix("key:").unwrap_or(l).trim())
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        Self { keys }
    }

    /// Read the list. A file that is not there is an empty list (nothing
    /// has been revoked yet); any other failure is an error, because a list
    /// that cannot be read must not be mistaken for an empty one.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.keys.contains(key)
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// Decode 64 hex characters into 32 bytes (the challenge as pd prints it).
pub fn hex32(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket::keys;

    const N: [u8; 32] = [7; 32];
    const S: [u8; 32] = [9; 32];

    fn setup() -> (SigningKey, SigningKey, String, Pass) {
        let auth = keys::generate();
        let device = keys::generate();
        let p = Pass::new(
            "did:plc:abc",
            Some("someone.test".into()),
            &device.verifying_key(),
            Duration::days(30),
        );
        let s = p.sign(&crate::Wire::FOJO, &auth);
        (auth, device, s, p)
    }

    fn check(
        token: &str,
        auth: &SigningKey,
        n: &[u8; 32],
        s: &[u8; 32],
    ) -> Result<Pass, PassError> {
        verify_presented(
            &crate::Wire::FOJO,
            token,
            &auth.verifying_key(),
            Utc::now(),
            Duration::seconds(60),
            n,
            s,
            &Revoked::default(),
        )
    }

    #[test]
    fn present_and_verify_roundtrip() {
        let (auth, device, s, p) = setup();
        assert!(s.starts_with("fojop1."));
        assert!(looks_like_pass(&crate::Wire::FOJO, &s));
        assert!(!looks_like_pass(&crate::Wire::FOJO, "fojo1.a.b"));
        let token = present(&crate::Wire::FOJO, &s, &device, &N, &S);
        assert_eq!(check(&token, &auth, &N, &S).unwrap(), p);
        assert_eq!(
            Pass::decode_unverified(&crate::Wire::FOJO, &token).unwrap(),
            p
        );
        assert_eq!(Pass::decode_unverified(&crate::Wire::FOJO, &s).unwrap(), p);
    }

    #[test]
    fn a_pass_alone_opens_nothing() {
        let (auth, _device, s, _) = setup();
        assert_eq!(check(&s, &auth, &N, &S), Err(PassError::NoProof));
        assert_eq!(
            check(&format!("{s}~"), &auth, &N, &S),
            Err(PassError::NoProof)
        );
        assert_eq!(
            check(&format!("{s}~AAAA"), &auth, &N, &S),
            Err(PassError::Proof)
        );
    }

    #[test]
    fn a_capture_replays_nowhere() {
        let (auth, device, s, _) = setup();
        let token = present(&crate::Wire::FOJO, &s, &device, &N, &S);
        // another join: another nonce
        assert_eq!(check(&token, &auth, &[8; 32], &S), Err(PassError::Proof));
        // another server: another id
        assert_eq!(check(&token, &auth, &N, &[1; 32]), Err(PassError::Proof));
    }

    #[test]
    fn someone_elses_key_cannot_present_it() {
        let (auth, _device, s, _) = setup();
        let thief = keys::generate();
        let token = present(&crate::Wire::FOJO, &s, &thief, &N, &S);
        assert_eq!(check(&token, &auth, &N, &S), Err(PassError::Proof));
    }

    #[test]
    fn a_proof_does_not_move_to_another_pass() {
        // same device key, two passes (say a second sign-in): the proof
        // made for one is not a proof for the other
        let auth = keys::generate();
        let device = keys::generate();
        let a = Pass::new(
            "did:plc:a",
            None,
            &device.verifying_key(),
            Duration::days(30),
        )
        .sign(&crate::Wire::FOJO, &auth);
        let b = Pass::new(
            "did:plc:b",
            None,
            &device.verifying_key(),
            Duration::days(30),
        )
        .sign(&crate::Wire::FOJO, &auth);
        let token_a = present(&crate::Wire::FOJO, &a, &device, &N, &S);
        let proof = token_a.split_once(PROOF_SEP).unwrap().1;
        assert_eq!(
            check(&format!("{b}~{proof}"), &auth, &N, &S),
            Err(PassError::Proof)
        );
    }

    #[test]
    fn rejects_forgery_tamper_expiry_and_version() {
        let (auth, device, s, p) = setup();
        let other = keys::generate();
        let token = present(&crate::Wire::FOJO, &s, &device, &N, &S);
        assert_eq!(check(&token, &other, &N, &S), Err(PassError::Signature));

        // swap the key in the payload for the thief's own: auth's signature breaks
        let thief = keys::generate();
        let evil = Pass {
            key: key_text(&thief.verifying_key()),
            ..p.clone()
        };
        let mut parts: Vec<&str> = s.split('.').collect();
        let evil_payload = B64.encode(serde_json::to_vec(&evil).unwrap());
        parts[1] = &evil_payload;
        let forged = present(&crate::Wire::FOJO, &parts.join("."), &thief, &N, &S);
        assert_eq!(check(&forged, &auth, &N, &S), Err(PassError::Signature));

        let late = Utc::now() + Duration::days(31);
        assert!(matches!(
            verify_presented(
                &crate::Wire::FOJO,
                &token,
                &auth.verifying_key(),
                late,
                Duration::zero(),
                &N,
                &S,
                &Revoked::default()
            ),
            Err(PassError::Expired(_))
        ));
        // an expired bare pass says expired, not "no proof"
        assert!(matches!(
            verify_presented(
                &crate::Wire::FOJO,
                &s,
                &auth.verifying_key(),
                late,
                Duration::zero(),
                &N,
                &S,
                &Revoked::default()
            ),
            Err(PassError::Expired(_))
        ));
        assert!(matches!(
            check(&token.replacen("fojop1", "fojop0", 1), &auth, &N, &S),
            Err(PassError::Version(_))
        ));
        // a ticket is not a pass and a pass is not a ticket
        assert!(crate::ticket::Ticket::verify(
            &crate::Wire::FOJO,
            &s,
            &auth.verifying_key(),
            Utc::now(),
            Duration::zero()
        )
        .is_err());
        let t = crate::ticket::Ticket::new("did:plc:abc", None, Duration::minutes(10))
            .sign(&crate::Wire::FOJO, &auth);
        assert!(check(&t, &auth, &N, &S).is_err());
    }

    #[test]
    fn revoked_by_key() {
        let (auth, device, s, p) = setup();
        let token = present(&crate::Wire::FOJO, &s, &device, &N, &S);
        let list = Revoked::parse(&format!(
            "# lost laptop, 2026-12-01\nkey:{}  # joanna\n\nAAAA\n",
            p.key
        ));
        assert_eq!(list.len(), 2);
        assert_eq!(
            verify_presented(
                &crate::Wire::FOJO,
                &token,
                &auth.verifying_key(),
                Utc::now(),
                Duration::zero(),
                &N,
                &S,
                &list
            ),
            Err(PassError::Revoked)
        );
        assert!(Revoked::parse("# nothing\n").is_empty());
        let dir = tempfile::tempdir().unwrap();
        assert!(Revoked::load(&dir.path().join("absent"))
            .unwrap()
            .is_empty());
        // a directory where the file should be is not an empty list
        assert!(Revoked::load(dir.path()).is_err());
    }

    /// One join, fixed bytes in and out. ed25519 signatures are
    /// deterministic, so pd's C (monocypher) must produce this exact token
    /// from the same inputs: fojo-net's tools/nettest/netpass_test.c holds
    /// the same constants. Change them in both places or in neither.
    #[test]
    fn fixed_vector_shared_with_pd() {
        use chrono::TimeZone;
        let auth = SigningKey::from_bytes(&[1; 32]);
        let device = SigningKey::from_bytes(&[2; 32]);
        let p = Pass {
            did: "did:plc:vector".into(),
            handle: Some("vector.test".into()),
            key: key_text(&device.verifying_key()),
            iat: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap(),
            exp: Utc.with_ymd_and_hms(2026, 12, 31, 0, 0, 0).unwrap(),
        };
        let s = p.sign(&crate::Wire::FOJO, &auth);
        let nonce: [u8; 32] = core::array::from_fn(|i| i as u8);
        let serverid: [u8; 32] = core::array::from_fn(|i| 0xa0 + i as u8);
        let token = present(&crate::Wire::FOJO, &s, &device, &nonce, &serverid);
        assert_eq!(s, VECTOR_PASS);
        assert_eq!(token, format!("{VECTOR_PASS}~{VECTOR_PROOF}"));
        let now = Utc.with_ymd_and_hms(2026, 12, 2, 0, 0, 0).unwrap();
        assert_eq!(
            verify_presented(
                &crate::Wire::FOJO,
                &token,
                &auth.verifying_key(),
                now,
                Duration::zero(),
                &nonce,
                &serverid,
                &Revoked::default()
            ),
            Ok(p)
        );
    }

    const VECTOR_PASS: &str = "fojop1.eyJkaWQiOiJkaWQ6cGxjOnZlY3RvciIsImhhbmRsZSI6InZlY3Rvci50ZXN0Iiwia2V5IjoiZ1RsM0RxaDlGMTlXbzFSbXcweC16TXVOaXBHMDdqZWlYZllQVzRfSnM1USIsImlhdCI6IjIwMjYtMTItMDFUMDA6MDA6MDBaIiwiZXhwIjoiMjAyNi0xMi0zMVQwMDowMDowMFoifQ.roSQw6YmlPAHK5u9LSug2-Il0YMKtWs7sTk39_ObaGqNk-6sLVaOJJaUlMyNFD33dNyi34miZhbQ94S0Qs2HAQ";
    const VECTOR_PROOF: &str =
        "99lz_9ePbpjQCLA-sm7_VSAbfuQiMQewoUppm_ZtV6161oDqxVkvyxHRWlgCLK5kw0x7YMZIOcZ2LSdZCubrCA";

    #[test]
    fn hex_and_key_text() {
        assert_eq!(hex32(&to_hex(&N)), Some(N));
        assert_eq!(hex32("zz"), None);
        assert_eq!(hex32(&"g".repeat(64)), None);
        let k = keys::generate().verifying_key();
        assert_eq!(key_from_text(&key_text(&k)).unwrap(), k);
        assert!(key_from_text("short").is_err());
    }
}
