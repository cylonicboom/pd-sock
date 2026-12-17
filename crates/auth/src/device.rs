//! Sign-in by code: for a game on a machine where opening a browser is
//! awkward or impossible (a Steam Deck in game mode, a TV).
//!
//! The helper asks for a grant, naming its device key. It gets back a
//! secret `device_code` to poll with and a short `user_code` for a person
//! to read off the game's screen. The person opens `/go` on any browser -
//! a phone - types the code and their handle, and signs in there the
//! ordinary way. The callback, instead of sending a ticket anywhere, parks
//! it in the grant; the helper's next poll takes it and the grant is gone.
//!
//! This is the shape of RFC 8628 (the device authorization grant) built on
//! our side, because auth is the OAuth client either way and the atproto
//! profile has no device grant of its own.
//!
//! What it trades: a person can be talked into approving a code that is on
//! someone else's screen. The defences are the usual ones - the code dies in
//! ten minutes, wrong codes are counted and throttled, and the page says in
//! plain words to stop unless the code is on your own game. What it does
//! not weaken: the pass is still bound to the device key that asked, so a
//! poll answer copied off the network signs nobody in.
//!
//! Nothing here touches disk. A restart forgets every pending grant.

use ed25519_dalek::VerifyingKey;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const GRANT_TTL: Duration = Duration::from_secs(600);
/// How often the helper should poll, in seconds.
pub const POLL_INTERVAL_SECS: u64 = 3;
/// Pending grants kept at once. Past this, new ones are refused until
/// some expire: a flood cannot grow the map without bound.
pub const MAX_GRANTS: usize = 500;
/// Wrong user codes tolerated per minute, across everyone, before `/go`
/// stops listening for a while. 20^8 codes and at most MAX_GRANTS live:
/// a guesser at this rate needs centuries.
pub const MAX_BAD_CODES_PER_MIN: usize = 30;

/// No vowels (no words, rude or otherwise), no digits to confuse with
/// letters. RFC 8628 section 6.1's own suggestion.
const ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";
const CODE_LEN: usize = 8;

/// What a finished sign-in leaves for the helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Granted {
    pub ticket: String,
    pub pass: Option<String>,
}

#[derive(Debug)]
pub struct Grant {
    pub user_code: String,
    pub key: VerifyingKey,
    started: Instant,
    granted: Option<Granted>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Poll {
    /// Nobody has finished signing in yet.
    Pending,
    /// Done. The grant is consumed: a second poll says `Gone`.
    Granted(Granted),
    /// Unknown, expired or already collected.
    Gone,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CodeError {
    /// Not a live code.
    Unknown,
    /// Too many wrong codes lately; try again in a minute.
    Throttled,
}

#[derive(Default)]
pub struct Grants {
    /// device_code -> grant
    by_device: HashMap<String, Grant>,
    bad_codes: Vec<Instant>,
}

/// `kxrd 7q2m`, `KXRD-7Q2M`, `kxrd7q2m` -> `KXRD7Q2M`. What a person types
/// on a phone is forgiven everything but being the wrong code.
pub fn normalize_code(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// `KXRD7Q2M` -> `KXRD-7Q2M`, for showing.
pub fn display_code(code: &str) -> String {
    if code.len() == CODE_LEN {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_string()
    }
}

fn random_user_code(rng: &mut impl rand::RngCore) -> String {
    use rand::Rng;
    (0..CODE_LEN)
        .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
        .collect()
}

fn random_device_code(rng: &mut impl rand::RngCore) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use base64::Engine;
    let mut b = [0u8; 32];
    rng.fill_bytes(&mut b);
    B64.encode(b)
}

impl Grants {
    fn prune(&mut self) {
        self.by_device
            .retain(|_, g| g.started.elapsed() < GRANT_TTL);
        self.bad_codes
            .retain(|t| t.elapsed() < Duration::from_secs(60));
    }

    /// Open a grant for a device key. Returns `(device_code, user_code)`,
    /// or `None` when the table is full.
    pub fn start(&mut self, key: VerifyingKey) -> Option<(String, String)> {
        self.prune();
        if self.by_device.len() >= MAX_GRANTS {
            return None;
        }
        let mut rng = rand::thread_rng();
        // a user code must be unique among the live ones
        let user_code = loop {
            let c = random_user_code(&mut rng);
            if !self.by_device.values().any(|g| g.user_code == c) {
                break c;
            }
        };
        let device_code = random_device_code(&mut rng);
        self.by_device.insert(
            device_code.clone(),
            Grant {
                user_code: user_code.clone(),
                key,
                started: Instant::now(),
                granted: None,
            },
        );
        Some((device_code, user_code))
    }

    /// A person typed a code at `/go`. Returns the device code it names,
    /// which rides the OAuth round trip to the callback. A grant that has
    /// already been signed in to is not offered twice.
    pub fn claim(&mut self, typed: &str) -> Result<String, CodeError> {
        self.prune();
        if self.bad_codes.len() >= MAX_BAD_CODES_PER_MIN {
            return Err(CodeError::Throttled);
        }
        let code = normalize_code(typed);
        match self
            .by_device
            .iter()
            .find(|(_, g)| g.user_code == code && g.granted.is_none())
        {
            Some((device, _)) => Ok(device.clone()),
            None => {
                self.bad_codes.push(Instant::now());
                Err(CodeError::Unknown)
            }
        }
    }

    /// The device key a grant was opened for, while it is still open.
    pub fn key_of(&mut self, device_code: &str) -> Option<VerifyingKey> {
        self.prune();
        self.by_device
            .get(device_code)
            .filter(|g| g.granted.is_none())
            .map(|g| g.key)
    }

    /// The callback finished a sign-in for this grant. `false` when the
    /// grant ran out while the person was signing in.
    pub fn fulfil(&mut self, device_code: &str, granted: Granted) -> bool {
        self.prune();
        match self.by_device.get_mut(device_code) {
            Some(g) if g.granted.is_none() => {
                g.granted = Some(granted);
                true
            }
            _ => false,
        }
    }

    /// The helper asks. A granted answer is handed over once.
    pub fn poll(&mut self, device_code: &str) -> Poll {
        self.prune();
        match self.by_device.get(device_code) {
            None => Poll::Gone,
            Some(g) if g.granted.is_none() => Poll::Pending,
            Some(_) => match self.by_device.remove(device_code).and_then(|g| g.granted) {
                Some(granted) => Poll::Granted(granted),
                None => Poll::Gone,
            },
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_device.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.by_device.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sockcore::ticket::keys;

    fn key() -> VerifyingKey {
        keys::generate().verifying_key()
    }

    fn granted() -> Granted {
        Granted {
            ticket: "fojo1.a.b".into(),
            pass: Some("fojop1.a.b".into()),
        }
    }

    #[test]
    fn codes_are_shaped_and_forgiving() {
        let mut g = Grants::default();
        let (device, user) = g.start(key()).unwrap();
        assert_eq!(user.len(), 8);
        assert!(user.bytes().all(|b| ALPHABET.contains(&b)));
        assert!(device.len() >= 40);
        assert_eq!(display_code(&user).len(), 9);
        assert_eq!(normalize_code(" kxrd-7q2m\n"), "KXRD7Q2M");
        // typed with a dash, in lower case, with spaces: still the code
        let shown = display_code(&user).to_lowercase();
        assert_eq!(g.claim(&format!(" {shown} ")).unwrap(), device);
    }

    #[test]
    fn the_whole_trip() {
        let mut g = Grants::default();
        let k = key();
        let (device, user) = g.start(k).unwrap();
        assert_eq!(g.poll(&device), Poll::Pending);
        assert_eq!(g.claim(&user).unwrap(), device);
        assert_eq!(g.key_of(&device), Some(k));
        assert!(g.fulfil(&device, granted()));
        // signed in to: the code is spent, and cannot be claimed again
        assert_eq!(g.claim(&user), Err(CodeError::Unknown));
        assert_eq!(g.key_of(&device), None);
        assert!(!g.fulfil(&device, granted()));
        // collected once
        assert_eq!(g.poll(&device), Poll::Granted(granted()));
        assert_eq!(g.poll(&device), Poll::Gone);
        assert!(g.is_empty());
    }

    #[test]
    fn unknown_codes_and_devices() {
        let mut g = Grants::default();
        assert_eq!(g.poll("nope"), Poll::Gone);
        assert_eq!(g.claim("BCDFGHJK"), Err(CodeError::Unknown));
        assert!(!g.fulfil("nope", granted()));
        // the device code is not the user code and the other way round
        let (device, user) = g.start(key()).unwrap();
        assert_eq!(g.claim(&device), Err(CodeError::Unknown));
        assert_eq!(g.poll(&user), Poll::Gone);
    }

    #[test]
    fn guessing_is_throttled() {
        let mut g = Grants::default();
        let (_, user) = g.start(key()).unwrap();
        for _ in 0..MAX_BAD_CODES_PER_MIN {
            assert_eq!(g.claim("BBBBBBBB"), Err(CodeError::Unknown));
        }
        // even the right code waits now
        assert_eq!(g.claim(&user), Err(CodeError::Throttled));
    }

    #[test]
    fn the_table_is_bounded_and_codes_do_not_collide() {
        let mut g = Grants::default();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..MAX_GRANTS {
            let (_, user) = g.start(key()).unwrap();
            assert!(seen.insert(user));
        }
        assert!(g.start(key()).is_none());
        assert_eq!(g.len(), MAX_GRANTS);
    }

    #[test]
    fn grants_expire() {
        let mut g = Grants::default();
        let (device, user) = g.start(key()).unwrap();
        // a machine up for less than the ttl cannot name a time that far back
        let Some(long_ago) = Instant::now().checked_sub(GRANT_TTL + Duration::from_secs(1)) else {
            return;
        };
        g.by_device.get_mut(&device).unwrap().started = long_ago;
        assert_eq!(g.claim(&user), Err(CodeError::Unknown));
        assert_eq!(g.poll(&device), Poll::Gone);
    }
}
