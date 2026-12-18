//! `fojo-helper verify` over the real wire, with no pd.
//!
//! the built binary is started the way pd starts it (fojo-net host-0003):
//! an argv, stdin from /dev/null, stdout and stderr into verify.log in the
//! data folder. a stub plays pd's side of the intercom, and a few lines of
//! std serve auth's `/pubkey`. the verdicts must be the sidecar's: they
//! come from the same `sockcore::verdict`.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use sockcore::pass::{self, Pass};
use sockcore::ticket::{keys, Ticket};

const DID: &str = "did:plc:joannajoannajoannajoanna";
type Cmd = (SocketAddr, u64, String);

/// pd's side of the intercom, and nothing else of pd.
struct StubPd {
    sock: UdpSocket,
    token: String,
}

impl StubPd {
    fn start(api_json: &Path, token: &str) -> Self {
        let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = sock.local_addr().unwrap().port();
        let info = serde_json::json!({
            "port": port, "token": token, "pid": std::process::id(), "proto": 96
        });
        std::fs::write(api_json, info.to_string()).unwrap();
        Self {
            sock,
            token: token.to_string(),
        }
    }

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
            Err(e) => panic!("stub pd recv: {e}"),
        };
        let msg = std::str::from_utf8(&buf[..n]).expect("utf-8 on the intercom");
        let mut parts = msg.splitn(3, ' ');
        assert_eq!(parts.next(), Some(self.token.as_str()), "token in {msg:?}");
        let id: u64 = parts.next().and_then(|s| s.parse().ok()).expect("an id");
        Some((from, id, parts.next().unwrap_or("").to_string()))
    }

    /// answer commands `ok` until one satisfies `want`.
    fn until(&self, within: Duration, what: &str, want: impl Fn(&str) -> bool) -> Cmd {
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no {what} from the helper in {within:?}");
            if let Some((from, id, line)) = self.recv(left) {
                let r = serde_json::json!({ "id": id, "ok": true, "text": "ok" });
                self.sock.send_to(r.to_string().as_bytes(), from).unwrap();
                if want(&line) {
                    return (from, id, line);
                }
            }
        }
    }

    fn subscriber(&self, within: Duration) -> SocketAddr {
        self.until(within, "subscribe", |l| l == "subscribe").0
    }

    /// push a `join` event shaped the way netverify.c sends it; return the
    /// verdict line that comes back.
    fn join(&self, to: SocketAddr, ev: serde_json::Value) -> String {
        self.sock.send_to(ev.to_string().as_bytes(), to).unwrap();
        let (from, _, line) = self.until(Duration::from_secs(5), "verdict", |l| {
            l.starts_with("verdict ")
        });
        assert_eq!(from, to, "the verdict comes from the subscribed socket");
        line
    }
}

/// auth's `/pubkey`, served by hand. answers every request with the PEM.
fn serve_pubkey(key: &SigningKey) -> String {
    let pem = keys::verifying_pem(&key.verifying_key()).unwrap();
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let (status, body) = if req.starts_with("GET /pubkey ") {
                ("200 OK", pem.clone())
            } else {
                ("404 Not Found", String::new())
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

/// a port nobody is listening on.
fn dead_url() -> String {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    drop(l);
    url
}

struct Rig {
    dir: tempfile::TempDir,
    helper: Option<Child>,
    started: Instant,
}

impl Rig {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            helper: None,
            started: Instant::now(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// pd's argv, pd's stdio.
    fn spawn(&mut self, auth: Option<&str>) {
        let log = std::fs::File::create(self.path("verify.log")).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fojo-helper"));
        cmd.arg("--data-dir")
            .arg(self.dir.path())
            .arg("verify")
            .arg("--api")
            .arg(self.path("api.json"));
        if let Some(a) = auth {
            cmd.arg("--auth").arg(a);
        }
        let child = cmd
            .env_remove("FOJO_CA_BUNDLE")
            .env_remove("SOCK_CA_BUNDLE")
            .env_remove("FOJO_DATA_DIR")
            .env_remove("RUST_LOG")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("spawning fojo-helper");
        self.started = Instant::now();
        self.helper = Some(child);
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.path("verify.log")).unwrap_or_default()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(mut c) = self.helper.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if std::thread::panicking() {
            eprintln!("--- verify.log ---\n{}--- end ---", self.log());
        }
    }
}

fn presented(auth: &SigningKey, nonce: &[u8; 32], serverid: &[u8; 32]) -> String {
    let device = keys::generate();
    let s = Pass::new(
        DID,
        Some("joanna.fojo.lan".into()),
        &device.verifying_key(),
        chrono::Duration::days(30),
    )
    .sign(&sockcore::Wire::FOJO, auth);
    pass::present(&sockcore::Wire::FOJO, &s, &device, nonce, serverid)
}

fn join_event(
    joinid: u64,
    ticket: &str,
    nonce: &[u8; 32],
    serverid: &[u8; 32],
) -> serde_json::Value {
    serde_json::json!({
        "event": "join", "joinid": joinid, "name": "Joanna", "uuid": "u-1",
        "ticket": ticket, "nonce": pass::to_hex(nonce), "serverid": pass::to_hex(serverid)
    })
}

/// the whole life pd gives it: start, lease, joins, SIGTERM.
#[test]
fn answers_joins_and_leaves_on_sigterm() {
    let auth = keys::generate();
    let url = serve_pubkey(&auth);
    let mut rig = Rig::new();
    let pd = StubPd::start(&rig.path("api.json"), "tok-host");
    rig.spawn(Some(&url));
    let sub = pd.subscriber(Duration::from_secs(10));
    // pd gives up on it 15 s in
    assert!(rig.started.elapsed() < Duration::from_secs(15));

    let (n, sid) = ([0x11u8; 32], [0x22u8; 32]);
    let token = presented(&auth, &n, &sid);
    assert_eq!(
        pd.join(sub, join_event(1, &token, &n, &sid)),
        format!("verdict 1 accept account:{DID}")
    );
    // the same proof at another server's challenge
    assert_eq!(
        pd.join(sub, join_event(2, &token, &n, &[0x33; 32])),
        "verdict 2 deny pass proof does not match"
    );
    // a pass signed by someone who is not auth
    let forged = presented(&keys::generate(), &n, &sid);
    assert_eq!(
        pd.join(sub, join_event(3, &forged, &n, &sid)),
        "verdict 3 deny bad signature"
    );
    // a ten-minute ticket still works, the way it does at the sidecar
    let t =
        Ticket::new(DID, None, chrono::Duration::minutes(10)).sign(&sockcore::Wire::FOJO, &auth);
    assert_eq!(
        pd.join(
            sub,
            serde_json::json!({"event":"join","joinid":4,"ticket":t})
        ),
        format!("verdict 4 accept account:{DID}")
    );
    assert_eq!(
        pd.join(sub, serde_json::json!({"event":"join","joinid":5})),
        "verdict 5 deny no ticket"
    );

    let mut child = rig.helper.take().unwrap();
    let pid = child.id().to_string();
    assert!(Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap()
        .success());
    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "still running 3 s after SIGTERM");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "exit after SIGTERM: {status}");
    let log = rig.log();
    assert!(log.contains("SIGTERM"), "verify.log: {log}");
    assert!(!log.contains('\x1b'), "no colour codes in a log file");
}

/// the lease is 30 s; it is renewed before it runs out.
#[test]
fn the_lease_is_renewed() {
    let auth = keys::generate();
    let url = serve_pubkey(&auth);
    let mut rig = Rig::new();
    let pd = StubPd::start(&rig.path("api.json"), "tok-lease");
    rig.spawn(Some(&url));
    pd.subscriber(Duration::from_secs(10));
    let first = Instant::now();
    pd.subscriber(Duration::from_secs(29));
    assert!(first.elapsed() < Duration::from_secs(30));
}

/// auth down: still listening (pd must not say "not answering"), and each
/// join is told why rather than left to time out.
#[test]
fn no_auth_key_still_listens_and_says_why() {
    let mut rig = Rig::new();
    let pd = StubPd::start(&rig.path("api.json"), "tok-dead");
    rig.spawn(Some(&dead_url()));
    let sub = pd.subscriber(Duration::from_secs(12));
    assert!(rig.started.elapsed() < Duration::from_secs(15));
    let (n, sid) = ([1u8; 32], [2u8; 32]);
    let token = presented(&keys::generate(), &n, &sid);
    assert_eq!(
        pd.join(sub, join_event(8, &token, &n, &sid)),
        "verdict 8 deny host cannot reach its sign-in service"
    );

    // no --auth and no sign-in to remember one from
    let mut rig = Rig::new();
    let pd = StubPd::start(&rig.path("api.json"), "tok-none");
    rig.spawn(None);
    let sub = pd.subscriber(Duration::from_secs(10));
    assert_eq!(
        pd.join(sub, join_event(9, &token, &n, &sid)),
        "verdict 9 deny host has no sign-in service set"
    );
}
