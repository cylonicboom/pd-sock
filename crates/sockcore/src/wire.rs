//! The names a deployment writes on its tickets and passes.
//!
//! A ticket starts `<ticket>.`, a pass `<pass>.`, and a pass's proof is
//! signed over `<proof_tag>\0` first. All three are signed or checked, so
//! they are wire format: change one and every ticket and pass already out
//! there stops working. That is the point of keeping them per deployment,
//! too: a pass from one deployment is never mistaken for another's.
//!
//! fojo's are [`Wire::FOJO`], and they are the default, so nothing that
//! already runs on them has to say so. Another deployment picks its own
//! with [`Wire::new`] and keeps them forever.

use std::borrow::Cow;
use std::fmt;

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wire {
    ticket: Cow<'static, str>,
    pass: Cow<'static, str>,
    proof_tag: Cow<'static, str>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WireError {
    #[error("{0} prefix is empty")]
    Empty(&'static str),
    #[error("{0} prefix {1:?} may hold only letters, digits, '-' and '_'")]
    Chars(&'static str, String),
    #[error("proof tag {0:?} may not hold a NUL")]
    Nul(String),
    #[error("ticket and pass prefixes are both {0:?}; they must differ")]
    Same(String),
}

fn check(what: &'static str, s: &str) -> Result<(), WireError> {
    if s.is_empty() {
        return Err(WireError::Empty(what));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(WireError::Chars(what, s.to_string()));
    }
    Ok(())
}

impl Wire {
    /// fojo's names: `fojo1` tickets, `fojop1` passes, proofs tagged
    /// `fojo-pass-proof-v1`. pd checks the proof in C with the same tag.
    pub const FOJO: Wire = Wire {
        ticket: Cow::Borrowed("fojo1"),
        pass: Cow::Borrowed("fojop1"),
        proof_tag: Cow::Borrowed("fojo-pass-proof-v1"),
    };

    /// A deployment's own names. Prefixes are letters, digits, `-` and
    /// `_` (they sit before a `.` and a pass is followed by a `~`), and
    /// the two must differ, since one field on the wire carries either.
    pub fn new(
        ticket: impl Into<String>,
        pass: impl Into<String>,
        proof_tag: impl Into<String>,
    ) -> Result<Self, WireError> {
        let (ticket, pass, proof_tag) = (ticket.into(), pass.into(), proof_tag.into());
        check("ticket", &ticket)?;
        check("pass", &pass)?;
        if ticket == pass {
            return Err(WireError::Same(ticket));
        }
        if proof_tag.is_empty() {
            return Err(WireError::Empty("proof tag"));
        }
        if proof_tag.contains('\0') {
            return Err(WireError::Nul(proof_tag));
        }
        Ok(Self {
            ticket: ticket.into(),
            pass: pass.into(),
            proof_tag: proof_tag.into(),
        })
    }

    pub fn ticket(&self) -> &str {
        &self.ticket
    }

    pub fn pass(&self) -> &str {
        &self.pass
    }

    /// The proof tag as signed: its text and one NUL.
    pub fn proof_tag_bytes(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.proof_tag.len() + 1);
        v.extend_from_slice(self.proof_tag.as_bytes());
        v.push(0);
        v
    }

    pub fn proof_tag(&self) -> &str {
        &self.proof_tag
    }
}

impl Default for Wire {
    fn default() -> Self {
        Self::FOJO
    }
}

impl fmt::Display for Wire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} / {} / {}", self.ticket, self.pass, self.proof_tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fojo_is_what_it_always_was() {
        let w = Wire::default();
        assert_eq!(w.ticket(), "fojo1");
        assert_eq!(w.pass(), "fojop1");
        assert_eq!(w.proof_tag_bytes(), b"fojo-pass-proof-v1\0");
        assert_eq!(
            Wire::new("fojo1", "fojop1", "fojo-pass-proof-v1").unwrap(),
            w
        );
    }

    #[test]
    fn bad_names_are_refused() {
        assert_eq!(Wire::new("", "p", "t"), Err(WireError::Empty("ticket")));
        assert!(matches!(
            Wire::new("a.b", "p", "t"),
            Err(WireError::Chars("ticket", _))
        ));
        assert!(matches!(
            Wire::new("t", "p~", "t"),
            Err(WireError::Chars("pass", _))
        ));
        assert_eq!(
            Wire::new("x1", "x1", "t"),
            Err(WireError::Same("x1".into()))
        );
        assert_eq!(Wire::new("t", "p", ""), Err(WireError::Empty("proof tag")));
        assert!(matches!(
            Wire::new("t", "p", "a\0b"),
            Err(WireError::Nul(_))
        ));
        assert!(Wire::new("sock1", "sockp1", "sock-pass-proof-v1").is_ok());
    }
}
