//! Sign-in tickets.
//!
//! `auth` runs the atproto OAuth dance and then issues one of these: a
//! short-lived statement "this DID signed in", signed with auth's ed25519
//! key. The helper hands it to pd at the seam; pd hands it to the sidecar
//! in a `join` event; the sidecar verifies it offline against auth's public
//! key and answers a verdict. Nothing on a game box ever talks to a PDS.
//!
//! Encoding: `<ticket>.<base64url(json payload)>.<base64url(signature)>`,
//! where `<ticket>` is the deployment's ticket prefix ([`Wire`]; fojo's is
//! `fojo1`). The version tag is signed too (it is prefixed to the payload bytes),
//! so a future format cannot be downgraded into this one.

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::wire::Wire;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Ticket {
    /// The account. A DID in this deployment; opaque past the seam.
    pub did: String,
    /// Handle at issue time, for display only. Never a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    pub iat: DateTime<Utc>,
    pub exp: DateTime<Utc>,
    /// Random, so two tickets for one DID differ and a replay can be
    /// spotted if anyone ever wants to.
    pub nonce: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TicketError {
    #[error("malformed ticket")]
    Malformed,
    #[error("unsupported ticket version {0:?}")]
    Version(String),
    #[error("bad signature")]
    Signature,
    #[error("ticket expired at {0}")]
    Expired(DateTime<Utc>),
    #[error("ticket not valid until {0}")]
    NotYet(DateTime<Utc>),
}

fn signed_bytes(wire: &Wire, payload_b64: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(wire.ticket().len() + 1 + payload_b64.len());
    v.extend_from_slice(wire.ticket().as_bytes());
    v.push(b'.');
    v.extend_from_slice(payload_b64.as_bytes());
    v
}

impl Ticket {
    pub fn new(did: impl Into<String>, handle: Option<String>, ttl: Duration) -> Self {
        let now = Utc::now();
        let mut nonce = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce);
        Self {
            did: did.into(),
            handle,
            iat: now,
            exp: now + ttl,
            nonce: B64.encode(nonce),
        }
    }

    pub fn sign(&self, wire: &Wire, key: &SigningKey) -> String {
        let payload = B64.encode(serde_json::to_vec(self).expect("ticket serialises"));
        let sig = key.sign(&signed_bytes(wire, &payload));
        format!("{}.{payload}.{}", wire.ticket(), B64.encode(sig.to_bytes()))
    }

    /// Split a ticket string into (version, payload b64, signature b64)
    /// without checking anything.
    fn split(s: &str) -> Result<(&str, &str, &str), TicketError> {
        let mut parts = s.trim().split('.');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(v), Some(p), Some(sig), None) => Ok((v, p, sig)),
            _ => Err(TicketError::Malformed),
        }
    }

    /// Decode the payload WITHOUT verifying the signature or the clock.
    /// For display on the machine that holds the ticket (the helper has no
    /// copy of auth's key). Never use the result to grant anything.
    pub fn decode_unverified(wire: &Wire, s: &str) -> Result<Self, TicketError> {
        let (ver, payload, _) = Self::split(s)?;
        if ver != wire.ticket() {
            return Err(TicketError::Version(ver.to_string()));
        }
        let json = B64.decode(payload).map_err(|_| TicketError::Malformed)?;
        serde_json::from_slice(&json).map_err(|_| TicketError::Malformed)
    }

    /// Verify a ticket string against auth's public key and the clock.
    /// `skew` is how much clock disagreement to tolerate on `iat`.
    pub fn verify(
        wire: &Wire,
        s: &str,
        key: &VerifyingKey,
        now: DateTime<Utc>,
        skew: Duration,
    ) -> Result<Self, TicketError> {
        let (ver, payload, sig) = Self::split(s)?;
        if ver != wire.ticket() {
            return Err(TicketError::Version(ver.to_string()));
        }
        let sig_bytes = B64.decode(sig).map_err(|_| TicketError::Malformed)?;
        let sig = Signature::from_slice(&sig_bytes).map_err(|_| TicketError::Malformed)?;
        key.verify(&signed_bytes(wire, payload), &sig)
            .map_err(|_| TicketError::Signature)?;
        let json = B64.decode(payload).map_err(|_| TicketError::Malformed)?;
        let t: Ticket = serde_json::from_slice(&json).map_err(|_| TicketError::Malformed)?;
        if now > t.exp {
            return Err(TicketError::Expired(t.exp));
        }
        if t.iat > now + skew {
            return Err(TicketError::NotYet(t.iat));
        }
        Ok(t)
    }
}

/// Key file helpers. PEM (PKCS#8) on disk so `openssl` can read them.
pub mod keys {
    use super::*;
    use ed25519_dalek::pkcs8::{
        DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey,
    };
    use std::path::Path;

    pub fn generate() -> SigningKey {
        SigningKey::generate(&mut rand::thread_rng())
    }

    pub fn save_signing(path: &Path, key: &SigningKey) -> anyhow::Result<()> {
        use std::io::Write;
        let pem = key.to_pkcs8_pem(ed25519_dalek::pkcs8::spki::der::pem::LineEnding::LF)?;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(path)?;
        f.write_all(pem.as_bytes())?;
        f.sync_all()?;
        Ok(())
    }

    pub fn load_signing(path: &Path) -> anyhow::Result<SigningKey> {
        let pem = std::fs::read_to_string(path)?;
        Ok(SigningKey::from_pkcs8_pem(&pem)?)
    }

    pub fn verifying_pem(key: &VerifyingKey) -> anyhow::Result<String> {
        Ok(key.to_public_key_pem(ed25519_dalek::pkcs8::spki::der::pem::LineEnding::LF)?)
    }

    pub fn verifying_from_pem(pem: &str) -> anyhow::Result<VerifyingKey> {
        Ok(VerifyingKey::from_public_key_pem(pem)?)
    }

    pub fn load_verifying(path: &Path) -> anyhow::Result<VerifyingKey> {
        verifying_from_pem(&std::fs::read_to_string(path)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_roundtrip() {
        let k = keys::generate();
        let t = Ticket::new(
            "did:plc:abc",
            Some("someone.test".into()),
            Duration::minutes(10),
        );
        let s = t.sign(&crate::Wire::FOJO, &k);
        assert!(s.starts_with("fojo1."));
        let back = Ticket::verify(
            &crate::Wire::FOJO,
            &s,
            &k.verifying_key(),
            Utc::now(),
            Duration::seconds(60),
        )
        .unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn rejects_wrong_key_tamper_and_expiry() {
        let k = keys::generate();
        let other = keys::generate();
        let t = Ticket::new("did:plc:abc", None, Duration::minutes(10));
        let s = t.sign(&crate::Wire::FOJO, &k);
        assert_eq!(
            Ticket::verify(
                &crate::Wire::FOJO,
                &s,
                &other.verifying_key(),
                Utc::now(),
                Duration::zero()
            ),
            Err(TicketError::Signature)
        );
        // tamper the payload
        let mut parts: Vec<&str> = s.split('.').collect();
        let evil = Ticket {
            did: "did:plc:evil".into(),
            ..t.clone()
        };
        let evil_payload = B64.encode(serde_json::to_vec(&evil).unwrap());
        parts[1] = &evil_payload;
        let tampered = parts.join(".");
        assert_eq!(
            Ticket::verify(
                &crate::Wire::FOJO,
                &tampered,
                &k.verifying_key(),
                Utc::now(),
                Duration::zero()
            ),
            Err(TicketError::Signature)
        );
        // expired
        let late = Utc::now() + Duration::hours(1);
        assert!(matches!(
            Ticket::verify(
                &crate::Wire::FOJO,
                &s,
                &k.verifying_key(),
                late,
                Duration::zero()
            ),
            Err(TicketError::Expired(_))
        ));
        // version downgrade
        assert!(matches!(
            Ticket::verify(
                &crate::Wire::FOJO,
                &s.replacen("fojo1", "fojo0", 1),
                &k.verifying_key(),
                Utc::now(),
                Duration::zero()
            ),
            Err(TicketError::Version(_))
        ));
    }

    #[test]
    fn decode_unverified_reads_payload_only() {
        let k = keys::generate();
        let t = Ticket::new("did:plc:abc", None, Duration::minutes(1));
        let s = t.sign(&crate::Wire::FOJO, &k);
        assert_eq!(
            Ticket::decode_unverified(&crate::Wire::FOJO, &s).unwrap(),
            t
        );
        // a bad signature still decodes; that is the point and the danger
        let mut parts: Vec<&str> = s.split('.').collect();
        parts[2] = "AAAA";
        assert!(Ticket::decode_unverified(&crate::Wire::FOJO, &parts.join(".")).is_ok());
        assert_eq!(
            Ticket::decode_unverified(&crate::Wire::FOJO, "nope"),
            Err(TicketError::Malformed)
        );
    }

    #[test]
    fn pem_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let k = keys::generate();
        let p = dir.path().join("auth.key");
        keys::save_signing(&p, &k).unwrap();
        let back = keys::load_signing(&p).unwrap();
        assert_eq!(back.to_bytes(), k.to_bytes());
        let pem = keys::verifying_pem(&k.verifying_key()).unwrap();
        assert_eq!(keys::verifying_from_pem(&pem).unwrap(), k.verifying_key());
    }
}
