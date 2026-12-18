//! the verdict path over the real wire, with no pd.
//!
//! `verdict.rs`'s unit tests cover what `decide` says. these cover what
//! they cannot: the built sidecar binary finding pd through `api.json`,
//! subscribing, and putting `verdict <joinid> accept|deny …` on the
//! socket. a stub plays pd's side of the intercom: it owns a loopback UDP
//! port, writes `api.json`, answers every command `ok`, and pushes `join`
//! events at whoever subscribed.
//!
//! the expected lines are the ones a real pd got from this sidecar on
//! 2026-12-01 (lan/README.md, "the verdicts, each way").

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use chrono::Duration as Ttl;
use ed25519_dalek::SigningKey;
use sockcore::ticket::{keys, Ticket};

const DID: &str = "did:plc:joannajoannajoannajoanna";
/// one command on the wire: who sent it, its id, the console line.
type Cmd = (SocketAddr, u64, String);

/// pd's side of the intercom, and nothing else of pd.
struct StubPd {
    sock: UdpSocket,
    token: String,
}

impl StubPd {
    /// bind a port and say so in `api.json`, the way pd does at startup.
    fn start(api_json: &Path, token: &str) -> Self {
        let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = sock.local_addr().unwrap().port();
        let info = serde_json::json!({
            "port": port, "token": token, "pid": std::process::id(), "proto": 96
        });
        // written beside and renamed: the sidecar may be reading right now
        let tmp = api_json.with_extension("json.tmp");
        std::fs::write(&tmp, info.to_string()).unwrap();
        std::fs::rename(&tmp, api_json).unwrap();
        Self {
            sock,
            token: token.to_string(),
        }
    }

    /// the next command, or `None` when `wait` runs out. a datagram that
    /// does not open with our token is a failure: pd would drop it.
    fn recv(&self, wait: Duration) -> Option<Cmd> {
        self.sock
            .set_read_timeout(Some(wait.max(Duration::from_millis(1))))
            .unwrap();
        let mut buf = [0u8; 4096];
        let (n, from) = match self.sock.recv_from(&mut buf) {
            Ok(x) => x,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return None
            }
            // windows reports an earlier send to a closed port here
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => return None,
            Err(e) => panic!("stub pd recv: {e}"),
        };
        let msg = std::str::from_utf8(&buf[..n]).expect("utf-8 on the intercom");
        let mut parts = msg.splitn(3, ' ');
        assert_eq!(parts.next(), Some(self.token.as_str()), "token in {msg:?}");
        let id: u64 = parts.next().and_then(|s| s.parse().ok()).expect("an id");
        Some((from, id, parts.next().unwrap_or("").to_string()))
    }

    fn reply(&self, to: SocketAddr, id: u64, text: &str) {
        let r = serde_json::json!({ "id": id, "ok": true, "text": text });
        self.sock.send_to(r.to_string().as_bytes(), to).unwrap();
    }

    /// answer commands `ok` until one satisfies `want`; hand that one back.
    fn until(&self, within: Duration, what: &str, want: impl Fn(&str) -> bool) -> Cmd {
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no {what} from the sidecar in {within:?}");
            if let Some((from, id, line)) = self.recv(left) {
                self.reply(from, id, "ok");
                if want(&line) {
                    return (from, id, line);
                }
            }
        }
    }

    /// wait for the sidecar's `subscribe`; events go to the address it
    /// came from.
    fn subscriber(&self, within: Duration) -> SocketAddr {
        self.until(within, "subscribe", |l| l == "subscribe").0
    }

    /// push a `join` event and return the verdict line that comes back.
    fn join(&self, to: SocketAddr, joinid: u64, ticket: Option<&str>) -> String {
        let mut ev = serde_json::json!({ "event": "join", "joinid": joinid, "name": "Player" });
        if let Some(t) = ticket {
            ev["ticket"] = t.into();
        }
        self.sock.send_to(ev.to_string().as_bytes(), to).unwrap();
        let (from, _, line) = self.until(Duration::from_secs(5), "verdict", |l| {
            l.starts_with("verdict ")
        });
        assert_eq!(from, to, "the verdict comes from the subscribed socket");
        line
    }
}

/// a run dir, the key `auth` would sign with, and a sidecar pointed at both.
struct Rig {
    dir: tempfile::TempDir,
    key: SigningKey,
    sidecar: Option<Child>,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let key = keys::generate();
        let pem = keys::verifying_pem(&key.verifying_key()).unwrap();
        std::fs::write(dir.path().join("auth.pub"), pem).unwrap();
        let servers = serde_json::json!({
            "version": 1,
            "servers": [{
                "name": "lan-team", "host": "lobby.fojo.lan", "port": 27100,
                "proto": 96, "standing": [format!("account:{DID}")]
            }]
        });
        std::fs::write(dir.path().join("servers.json"), servers.to_string()).unwrap();
        Self {
            dir,
            key,
            sidecar: None,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn api_json(&self) -> PathBuf {
        self.path("api.json")
    }

    /// the built binary, configured the way deploy/compose.yaml does it:
    /// by environment, no config file.
    fn spawn(&mut self, verify: &str) {
        let log = std::fs::File::create(self.path("sidecar.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_sidecar"))
            .arg("run")
            .env_remove("FOJO_CA_BUNDLE")
            .env_remove("SOCK_CA_BUNDLE")
            .env("SIDECAR_CONFIG", self.path("no-such.toml"))
            .env("SIDECAR_INSTANCE", "lan-team")
            .env("SIDECAR_SERVERS_URL", self.path("servers.json"))
            .env("SIDECAR_STANDING_FILE", self.path("standing.list"))
            .env("SIDECAR_LOG_DIR", self.dir.path())
            .env("SIDECAR_API_JSON", self.api_json())
            .env("SIDECAR_STATUS_FILE", self.path("status.json"))
            .env("SIDECAR_AUTH_PUBKEY", self.path("auth.pub"))
            .env("SIDECAR_POLL_SECS", "60")
            .env("SIDECAR_VERIFY", verify)
            .env("RUST_LOG", "debug")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("spawning the sidecar binary");
        self.sidecar = Some(child);
    }

    fn ticket(&self, ttl: Ttl) -> String {
        Ticket::new(DID, Some("joanna.fojo.lan".into()), ttl).sign(&sockcore::Wire::FOJO, &self.key)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(mut c) = self.sidecar.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        // a failed test shows what the sidecar thought was happening
        if std::thread::panicking() {
            if let Ok(log) = std::fs::read_to_string(self.path("sidecar.log")) {
                eprintln!("--- sidecar.log ---\n{log}--- end ---");
            }
        }
    }
}

/// pd up first, then a `--verify required` sidecar that has subscribed.
fn required() -> (Rig, StubPd, SocketAddr) {
    let mut rig = Rig::new();
    let pd = StubPd::start(&rig.api_json(), "tok-one");
    rig.spawn("required");
    let sub = pd.subscriber(Duration::from_secs(10));
    (rig, pd, sub)
}

#[test]
fn no_ticket_is_denied() {
    let (_rig, pd, sub) = required();
    assert_eq!(pd.join(sub, 1, None), "verdict 1 deny no ticket");
    // pd sends an empty string when the client passed --ticket ""
    assert_eq!(pd.join(sub, 2, Some("")), "verdict 2 deny no ticket");
}

#[test]
fn expired_ticket_is_denied() {
    let (rig, pd, sub) = required();
    let t = rig.ticket(Ttl::hours(-2));
    assert_eq!(pd.join(sub, 3, Some(&t)), "verdict 3 deny ticket expired");
}

#[test]
fn ticket_from_another_key_is_denied() {
    let (_rig, pd, sub) = required();
    let t = Ticket::new(DID, None, Ttl::minutes(10)).sign(&sockcore::Wire::FOJO, &keys::generate());
    assert_eq!(pd.join(sub, 4, Some(&t)), "verdict 4 deny bad signature");
}

#[test]
fn good_ticket_is_accepted_with_its_did() {
    let (rig, pd, sub) = required();
    let t = rig.ticket(Ttl::minutes(10));
    assert_eq!(
        pd.join(sub, 5, Some(&t)),
        format!("verdict 5 accept account:{DID}")
    );
    // and the subscription outlives a verdict: the next join is answered too
    assert_eq!(pd.join(sub, 6, None), "verdict 6 deny no ticket");
}

/// the other thing the sidecar says on this wire: after writing the
/// standing file it nudges pd, from a socket of its own.
#[test]
fn standing_file_is_written_and_pd_is_nudged() {
    let mut rig = Rig::new();
    let pd = StubPd::start(&rig.api_json(), "tok-one");
    rig.spawn("required");
    pd.until(Duration::from_secs(10), "reload nudge", |l| {
        l == "captain standing reload"
    });
    let standing = std::fs::read_to_string(rig.path("standing.list")).unwrap();
    assert!(
        standing.lines().any(|l| l == format!("account:{DID}")),
        "standing.list: {standing:?}"
    );
}

/// verify = off: the sidecar still fills the files and nudges, and never
/// subscribes, so pd decides joins by itself.
#[test]
fn verify_off_never_subscribes() {
    let mut rig = Rig::new();
    let pd = StubPd::start(&rig.api_json(), "tok-one");
    rig.spawn("off");
    let (nudger, _, _) = pd.until(Duration::from_secs(10), "reload nudge", |l| {
        l == "captain standing reload"
    });
    // a join pushed at the only address we know gets no answer either
    let ev = serde_json::json!({ "event": "join", "joinid": 9 });
    let _ = pd.sock.send_to(ev.to_string().as_bytes(), nudger);
    let quiet = Instant::now() + Duration::from_secs(2);
    while Instant::now() < quiet {
        if let Some((_, _, line)) = pd.recv(quiet.saturating_duration_since(Instant::now())) {
            panic!("verify = off, and the sidecar said {line:?}");
        }
    }
}

/// pd restarts: new port, new token, api.json rewritten. the sidecar is
/// not restarted and has to find the new pd by rereading the file. it
/// looks every second (sockcore::verdict::API_JSON_EVERY), so this must not take
/// until the next subscribe renewal (20 s).
#[test]
fn a_restarted_pd_is_found_through_api_json() {
    let (rig, pd, sub) = required();
    assert_eq!(pd.join(sub, 1, None), "verdict 1 deny no ticket");
    drop(pd);

    let pd = StubPd::start(&rig.api_json(), "tok-two");
    let sub = pd.subscriber(Duration::from_secs(8));
    let t = rig.ticket(Ttl::minutes(10));
    assert_eq!(
        pd.join(sub, 1, Some(&t)),
        format!("verdict 1 accept account:{DID}")
    );
}

/// the sidecar is up before pd has written api.json at all. same look,
/// same wait.
#[test]
fn a_pd_that_starts_late_is_found() {
    let mut rig = Rig::new();
    rig.spawn("required");
    std::thread::sleep(Duration::from_millis(500));
    let pd = StubPd::start(&rig.api_json(), "tok-late");
    let sub = pd.subscriber(Duration::from_secs(8));
    assert_eq!(pd.join(sub, 7, None), "verdict 7 deny no ticket");
}
