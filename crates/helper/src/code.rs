//! Sign-in by code, the helper's half (auth's is `crates/auth/src/device.rs`).
//!
//! `fojo-helper login --code` asks auth for a pair of codes, tells whoever
//! is watching (a person at a terminal, or pd, which started us and reads
//! `signin.json`) the short one and where to type it, and polls until the
//! person has signed in on some browser - their phone. Then it saves the
//! ticket and the pass exactly as the browser flow does.
//!
//! `signin.json` is how pd follows along without reading our output: pd
//! reads files, and it has no JSON parser, so every value it wants is a
//! flat top-level string or number with nothing in it that needs escaping.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::store::{self, SavedPass, SavedTicket, Store};

pub const STATUS_FILE: &str = "signin.json";

/// What pd (or anything else) reads to follow a sign-in.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Status {
    /// Whatever the starter passed as `--run`, echoed, so a reader can tell
    /// this sign-in's file from one left by the last.
    pub run: String,
    /// `starting` | `waiting` | `done` | `failed`
    pub state: String,
    /// The code to type, as shown: `KXRD-7Q2M`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// Where to type it: short enough to type on a phone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The same with the code in it: what a QR code or a button opens.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub open: String,
    /// `open` as a QR code: rows of 0 and 1, top to bottom, joined by `/`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub qr: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub expires_unix: i64,
    /// `done`: who signed in. `failed`: why.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// Text pd can lift out without a JSON parser: printable ASCII, and none
/// of the three characters that would need escaping or end the string.
pub fn plain(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '"' | '\\' => '\'',
            c if c.is_ascii() && !c.is_ascii_control() => c,
            _ => '?',
        })
        .take(160)
        .collect()
}

/// A QR code for `text` as rows of 0/1 joined by `/`, with no quiet zone
/// (whoever draws it adds the margin). Lowest error correction on purpose:
/// it is drawn on a screen in clean black and white, where bigger modules
/// help a phone's camera more than redundancy does.
pub fn qr_rows(text: &str) -> Result<String> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L)
        .map_err(|e| anyhow!("qr: {e}"))?;
    let w = code.width();
    let cells = code.to_colors();
    Ok(cells
        .chunks(w)
        .map(|row| {
            row.iter()
                .map(|c| if *c == qrcode::Color::Dark { '1' } else { '0' })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/"))
}

pub struct Reporter {
    path: Option<PathBuf>,
    run: String,
}

impl Reporter {
    pub fn new(path: Option<PathBuf>, run: Option<String>) -> Self {
        Self {
            path,
            run: plain(run.as_deref().unwrap_or("")),
        }
    }

    pub fn write(&self, mut s: Status) {
        s.run = self.run.clone();
        let Some(path) = &self.path else { return };
        // a status nobody can read is not worth failing a sign-in over
        if let Ok(json) = serde_json::to_vec_pretty(&s) {
            if let Err(e) = store::write_atomic(path, &json, false) {
                tracing::warn!("could not write {}: {e:#}", path.display());
            }
        }
    }

    pub fn state(&self, state: &str, note: &str) {
        self.write(Status {
            state: state.into(),
            note: plain(note),
            ..Default::default()
        });
    }
}

#[derive(Deserialize)]
struct StartReply {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: String,
    expires_in: u64,
    #[serde(default)]
    interval: u64,
}

#[derive(Deserialize)]
struct PollReply {
    status: String,
    #[serde(default)]
    ticket: Option<String>,
    #[serde(default)]
    pass: Option<String>,
}

/// The address a person is sent to must be auth's own: this is what stops
/// a tampered reply from walking them to a look-alike page.
fn same_site(auth: &str, link: &str) -> bool {
    let base = auth.trim_end_matches('/');
    link.strip_prefix(base)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn client() -> Result<reqwest::Client> {
    Ok(sockcore::http::with_env_ca_bundle(
        reqwest::Client::builder()
            .user_agent(concat!("fojo-helper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20)),
    )?
    .build()?)
}

/// The whole flow. `report` is told each step; the terminal is too.
pub async fn login(store: &Store, auth: &str, report: &Reporter) -> Result<()> {
    report.state("starting", "");
    let auth = auth.trim_end_matches('/');
    if !(auth.starts_with("https://") || auth.starts_with("http://127.0.0.1")) {
        bail!("the sign-in address must be https");
    }
    let device = store.device_key();
    let http = client()?;

    let start: StartReply = http
        .post(format!("{auth}/device/start"))
        .form(&[("key", sockcore::pass::key_text(&device.verifying_key()))])
        .send()
        .await
        .with_context(|| format!("asking {auth} for a code"))?
        .error_for_status()
        .with_context(|| format!("{auth} would not open a sign-in by code"))?
        .json()
        .await
        .context("auth's answer was not the codes")?;
    if !same_site(auth, &start.verification_uri)
        || !same_site(auth, &start.verification_uri_complete)
    {
        bail!("auth sent a sign-in address that is not its own; not showing it");
    }

    let expires = chrono::Utc::now() + chrono::Duration::seconds(start.expires_in as i64);
    report.write(Status {
        state: "waiting".into(),
        code: plain(&start.user_code),
        url: plain(&start.verification_uri),
        open: plain(&start.verification_uri_complete),
        qr: qr_rows(&start.verification_uri_complete).unwrap_or_default(),
        expires_unix: expires.timestamp(),
        ..Default::default()
    });
    println!(
        "on any browser (your phone is fine) open\n  {}\nand enter the code\n  {}\nwaiting up to {} minutes…",
        start.verification_uri,
        start.user_code,
        start.expires_in / 60
    );

    let every = Duration::from_secs(start.interval.clamp(1, 30));
    let mut misses = 0u32;
    let granted = loop {
        tokio::time::sleep(every).await;
        if chrono::Utc::now() > expires {
            bail!("the code ran out before anyone signed in");
        }
        let reply = async {
            http.post(format!("{auth}/device/poll"))
                .form(&[("device_code", start.device_code.as_str())])
                .send()
                .await?
                .error_for_status()?
                .json::<PollReply>()
                .await
        }
        .await;
        match reply {
            Ok(r) if r.status == "pending" => misses = 0,
            Ok(r) if r.status == "granted" => break r,
            Ok(_) => bail!("the code ran out before anyone signed in"),
            // a dropped connection is not the end of a sign-in
            Err(e) => {
                misses += 1;
                if misses >= 10 {
                    return Err(e).context("lost touch with auth while waiting");
                }
            }
        }
    };

    let ticket = granted
        .ticket
        .ok_or_else(|| anyhow!("auth granted the sign-in but sent no ticket"))?;
    let saved = SavedTicket::from_ticket(&ticket, None)
        .context("auth sent back something that is not a ticket")?;
    store.save_ticket(&saved)?;
    let who = saved.handle.clone().unwrap_or_else(|| saved.did.clone());
    match granted.pass {
        Some(p) => {
            let sp = SavedPass::new(&p, &device, &saved.did, saved.handle.clone())
                .context("auth sent a pass this helper will not keep")?;
            store.save_pass(&sp)?;
            println!(
                "signed in as {who}; pass good until {}\nsaved to {} (holds this machine's key: keep it private)",
                sp.exp.to_rfc3339(),
                store.pass_path().display()
            );
        }
        None => println!(
            "signed in as {who}; this auth issued no pass, only a ticket that lasts minutes"
        ),
    }
    report.state("done", &who);
    Ok(())
}

/// Where a sign-in's status goes when the starter did not say: beside the
/// ticket, where pd looks.
pub fn default_status_path(store: &Store) -> PathBuf {
    store
        .ticket_path()
        .parent()
        .unwrap_or(Path::new("."))
        .join(STATUS_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_needs_no_escaping() {
        assert_eq!(plain("a \"b\" \\ c"), "a 'b' ' c");
        assert_eq!(plain("tab\there\nñ"), "tab?here??");
        assert_eq!(plain(&"x".repeat(500)).len(), 160);
    }

    #[test]
    fn links_must_be_auths_own() {
        let a = "https://auth.example.org";
        assert!(same_site(a, "https://auth.example.org/go"));
        assert!(same_site(
            "https://auth.example.org/",
            "https://auth.example.org/go?code=X"
        ));
        assert!(!same_site(a, "https://auth.example.org.evil.test/go"));
        assert!(!same_site(a, "https://evil.test/go"));
        assert!(!same_site(a, "https://auth.example.org"));
        assert!(!same_site(a, "http://auth.example.org/go"));
    }

    #[test]
    #[ignore = "prints a sample for pd's own tests"]
    fn print_sample_qr() {
        println!(
            "QR={}",
            qr_rows("https://auth.baeddel.institute/go?code=KXRDQMBC").unwrap()
        );
    }

    #[test]
    fn qr_is_square_rows_of_bits() {
        let rows = qr_rows("https://auth.example.org/go?code=KXRDQMBC").unwrap();
        let rows: Vec<&str> = rows.split('/').collect();
        assert!(rows.len() >= 21);
        assert!(rows.iter().all(|r| r.len() == rows.len()));
        assert!(rows
            .iter()
            .all(|r| r.bytes().all(|b| b == b'0' || b == b'1')));
        // the finder pattern's corner: seven dark cells
        assert_eq!(&rows[0][..7], "1111111");
    }

    /// A stand-in auth on loopback: /device/start hands out codes for the
    /// key it is sent, /device/poll says pending twice and then grants a
    /// ticket and a pass minted for that key - what the real one does once
    /// a person has signed in. `evil` makes it advertise someone else's
    /// address to send the person to.
    async fn fake_auth(
        evil: bool,
    ) -> (
        String,
        ed25519_dalek::SigningKey,
        tokio::task::JoinHandle<()>,
    ) {
        use sockcore::pass::Pass;
        use sockcore::ticket::{keys, Ticket};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let auth_key = keys::generate();
        let (b, k) = (base.clone(), auth_key.clone());
        let task = tokio::spawn(async move {
            let mut device_key = None;
            let mut polls = 0;
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = vec![0u8; 8192];
                let mut n = 0;
                // headers, then as much body as content-length says
                let req = loop {
                    let got = sock.read(&mut buf[n..]).await.unwrap_or(0);
                    if got == 0 {
                        break String::from_utf8_lossy(&buf[..n]).to_string();
                    }
                    n += got;
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if text.len() >= end + 4 + len {
                            break text;
                        }
                    }
                };
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                let reply = if req.starts_with("POST /device/start") {
                    let key = body.strip_prefix("key=").unwrap_or("");
                    device_key = sockcore::pass::key_from_text(key).ok();
                    let site = if evil {
                        "https://evil.test"
                    } else {
                        b.as_str()
                    };
                    serde_json::json!({
                        "device_code": "secret-device-code", "user_code": "KXRD-QMBC",
                        "verification_uri": format!("{site}/go"),
                        "verification_uri_complete": format!("{site}/go?code=KXRDQMBC"),
                        "expires_in": 600, "interval": 1,
                    })
                } else if req.starts_with("POST /device/poll")
                    && body == "device_code=secret-device-code"
                {
                    polls += 1;
                    if polls < 3 {
                        serde_json::json!({ "status": "pending" })
                    } else {
                        let dk = device_key.unwrap();
                        let t = Ticket::new(
                            "did:plc:abc",
                            Some("someone.test".into()),
                            chrono::Duration::minutes(10),
                        )
                        .sign(&sockcore::Wire::FOJO, &k);
                        let p = Pass::new(
                            "did:plc:abc",
                            Some("someone.test".into()),
                            &dk,
                            chrono::Duration::days(30),
                        )
                        .sign(&sockcore::Wire::FOJO, &k);
                        serde_json::json!({ "status": "granted", "ticket": t, "pass": p })
                    }
                } else {
                    serde_json::json!({ "status": "gone" })
                };
                let text = reply.to_string();
                let _ = sock
                    .write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len()).as_bytes())
                    .await;
            }
        });
        (base, auth_key, task)
    }

    #[tokio::test]
    async fn the_whole_sign_in_by_code() {
        let (base, auth_key, task) = fake_auth(false).await;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let status = dir.path().join(STATUS_FILE);
        let report = Reporter::new(Some(status.clone()), Some("r1".into()));

        // watch the status file go by while the flow runs
        let watch = {
            let status = status.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                for _ in 0..200 {
                    if let Ok(s) = std::fs::read_to_string(&status) {
                        if let Ok(s) = serde_json::from_str::<Status>(&s) {
                            if seen.last() != Some(&s) {
                                let done = s.state == "done";
                                seen.push(s);
                                if done {
                                    break;
                                }
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                seen
            })
        };
        login(&store, &base, &report).await.unwrap();
        let seen = watch.await.unwrap();
        task.abort();

        let waiting = seen
            .iter()
            .find(|s| s.state == "waiting")
            .expect("a waiting status");
        assert_eq!(waiting.code, "KXRD-QMBC");
        assert_eq!(waiting.url, format!("{base}/go"));
        assert_eq!(waiting.open, format!("{base}/go?code=KXRDQMBC"));
        assert!(waiting.qr.contains('/'));
        assert!(waiting.expires_unix > chrono::Utc::now().timestamp());
        assert!(seen.iter().all(|s| s.run == "r1"));
        let last = seen.last().unwrap();
        assert_eq!(
            (last.state.as_str(), last.note.as_str()),
            ("done", "someone.test")
        );

        // what it left: a ticket, and a pass that works with the key beside it
        assert_eq!(store.load_ticket().unwrap().unwrap().did, "did:plc:abc");
        let sp = store.load_pass().unwrap().unwrap();
        let (n, s) = ([1u8; 32], [2u8; 32]);
        let token = sockcore::pass::present(
            &sockcore::Wire::FOJO,
            &sp.pass,
            &sp.device_key().unwrap(),
            &n,
            &s,
        );
        sockcore::pass::verify_presented(
            &sockcore::Wire::FOJO,
            &token,
            &auth_key.verifying_key(),
            chrono::Utc::now(),
            chrono::Duration::zero(),
            &n,
            &s,
            &sockcore::pass::Revoked::default(),
        )
        .unwrap();
        // the status file never held the device code or the key
        let text = std::fs::read_to_string(&status).unwrap();
        assert!(!text.contains("secret-device-code") && !text.contains(&sp.key));
    }

    #[tokio::test]
    async fn an_address_that_is_not_auths_is_not_shown() {
        let (base, _, task) = fake_auth(true).await;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let status = dir.path().join(STATUS_FILE);
        let report = Reporter::new(Some(status.clone()), None);
        let err = login(&store, &base, &report).await.unwrap_err();
        task.abort();
        assert!(format!("{err:#}").contains("not its own"), "{err:#}");
        // nothing with evil.test in it ever reached the file the game reads
        let text = std::fs::read_to_string(&status).unwrap_or_default();
        assert!(!text.contains("evil.test"), "{text}");
        assert!(store.load_pass().unwrap().is_none());
        // and a sign-in address that is not https is refused outright
        assert!(login(&store, "http://auth.example.org", &report)
            .await
            .is_err());
    }

    #[test]
    fn status_file_is_flat_and_carries_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATUS_FILE);
        let r = Reporter::new(Some(path.clone()), Some("run-42".into()));
        r.write(Status {
            state: "waiting".into(),
            code: "KXRD-QMBC".into(),
            url: "https://auth.example.org/go".into(),
            open: "https://auth.example.org/go?code=KXRDQMBC".into(),
            qr: "101/010/101".into(),
            expires_unix: 1798675200,
            ..Default::default()
        });
        let text = std::fs::read_to_string(&path).unwrap();
        for want in [
            "\"run\": \"run-42\"",
            "\"state\": \"waiting\"",
            "\"code\": \"KXRD-QMBC\"",
            "\"url\": \"https://auth.example.org/go\"",
            "\"qr\": \"101/010/101\"",
            "\"expires_unix\": 1798675200",
        ] {
            assert!(text.contains(want), "{want} not in {text}");
        }
        assert!(!text.contains('\\'));
        r.state("failed", "auth said \"no\"");
        let s: Status = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(s.state, "failed");
        assert_eq!(s.note, "auth said 'no'");
        assert_eq!(s.run, "run-42");
        // no path: nothing written, nothing breaks
        Reporter::new(None, None).state("done", "x");
    }
}
