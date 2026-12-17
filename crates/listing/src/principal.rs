//! Principals: the prefixed strings pd compares byte-for-byte.
//!
//! pd attaches no meaning to what follows the prefix. The services are the
//! only place that knows a DID is a DID.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One principal, as it appears in a standing file or a diary line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Principal {
    /// `account:<opaque>` — only ever set on a client by a verdict. In this
    /// deployment the payload is a DID, but pd does not know that.
    Account(String),
    /// `pk:<base64 ed25519 public key>` — the captain key a client proved
    /// on join.
    Pk(String),
    /// `uuid:<v7>` — an identifier, never a credential. Refused in standing
    /// lists; fine as a cooldown key or a diary field.
    Uuid(String),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PrincipalError {
    #[error("principal has no prefix: {0:?}")]
    NoPrefix(String),
    #[error("unknown principal kind {0:?}")]
    UnknownKind(String),
    #[error("empty principal payload")]
    Empty,
    #[error("principal payload has whitespace or control characters")]
    BadChars,
}

impl Principal {
    pub fn kind(&self) -> &'static str {
        match self {
            Principal::Account(_) => "account",
            Principal::Pk(_) => "pk",
            Principal::Uuid(_) => "uuid",
        }
    }

    pub fn payload(&self) -> &str {
        match self {
            Principal::Account(s) | Principal::Pk(s) | Principal::Uuid(s) => s,
        }
    }

    /// Whether this principal may appear in a standing list. `uuid:` may
    /// not: a UUID prints on profile pages and in records, so it can never
    /// be a credential.
    pub fn allowed_standing(&self) -> bool {
        !matches!(self, Principal::Uuid(_))
    }

    pub fn account(did: impl Into<String>) -> Self {
        Principal::Account(did.into())
    }
}

impl FromStr for Principal {
    type Err = PrincipalError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let Some((kind, payload)) = s.split_once(':') else {
            return Err(PrincipalError::NoPrefix(s.to_string()));
        };
        if payload.is_empty() {
            return Err(PrincipalError::Empty);
        }
        if payload.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(PrincipalError::BadChars);
        }
        let payload = payload.to_string();
        match kind {
            "account" => Ok(Principal::Account(payload)),
            "pk" => Ok(Principal::Pk(payload)),
            "uuid" => Ok(Principal::Uuid(payload)),
            other => Err(PrincipalError::UnknownKind(other.to_string())),
        }
    }
}

impl fmt::Display for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind(), self.payload())
    }
}

impl Serialize for Principal {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Principal {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_three_kinds() {
        assert_eq!(
            "account:did:plc:abc".parse::<Principal>().unwrap(),
            Principal::Account("did:plc:abc".into())
        );
        assert_eq!(
            "pk:AAAA".parse::<Principal>().unwrap(),
            Principal::Pk("AAAA".into())
        );
        assert_eq!(
            "uuid:018f".parse::<Principal>().unwrap(),
            Principal::Uuid("018f".into())
        );
    }

    #[test]
    fn did_colons_survive() {
        let p: Principal = "account:did:web:example.com:user".parse().unwrap();
        assert_eq!(p.payload(), "did:web:example.com:user");
        assert_eq!(p.to_string(), "account:did:web:example.com:user");
    }

    #[test]
    fn refuses_bad_input() {
        assert!(matches!(
            "018f-bare".parse::<Principal>(),
            Err(PrincipalError::NoPrefix(_))
        ));
        assert!(matches!(
            "key:abc".parse::<Principal>(),
            Err(PrincipalError::UnknownKind(_))
        ));
        assert!(matches!(
            "pk:".parse::<Principal>(),
            Err(PrincipalError::Empty)
        ));
        assert!(matches!(
            "pk:a b".parse::<Principal>(),
            Err(PrincipalError::BadChars)
        ));
    }

    #[test]
    fn uuid_not_standing() {
        assert!(!Principal::Uuid("x".into()).allowed_standing());
        assert!(Principal::Pk("x".into()).allowed_standing());
        assert!(Principal::Account("x".into()).allowed_standing());
    }

    #[test]
    fn serde_roundtrip() {
        let p = Principal::Account("did:plc:z".into());
        let j = serde_json::to_string(&p).unwrap();
        assert_eq!(j, "\"account:did:plc:z\"");
        let back: Principal = serde_json::from_str(&j).unwrap();
        assert_eq!(back, p);
    }
}
