//! The build record: which build this server runs, written to the operator's
//! repo as `institute.baeddel.net.build` under the instance name, beside the
//! server record (lexicons/institute/baeddel/net/build.json).
//!
//! pd says which build it is in api.json (build, build_label, channel,
//! modset); this copies those into the record when pd starts and again each
//! time it restarts. pd is not trusted for the record's shape: a value that
//! is not what the lexicon allows is dropped with a warning, never written.
//! An older pd writes none of the four, and then nothing is written.
//!
//! Off unless `pds_url`, `record_handle` and `record_password_file` are all
//! set. The password is an app password, read from its file at each write;
//! neither it nor the session token is ever logged.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context};
use serde_json::{json, Map, Value};
use sockcore::intercom::ApiInfo;
use tokio::sync::watch;

pub const COLLECTION: &str = "institute.baeddel.net.build";

/// Longest `build_label` written, in characters (the lexicon's maxLength).
pub const LABEL_MAX: usize = 64;

const CHANNELS: [&str; 3] = ["stable", "test", "unpublished"];

/// How often api.json is looked at for a restarted pd.
const POLL: Duration = Duration::from_secs(5);
/// How long to wait after a failed write before trying again.
const RETRY: Duration = Duration::from_secs(60);

/// What the record says, every field already checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildRecord {
    pub build: Option<String>,
    pub build_label: Option<String>,
    pub channel: Option<String>,
    pub modset: Option<String>,
}

fn is_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl BuildRecord {
    /// Check what pd wrote. Returns the record and a line per value dropped.
    /// An empty value is absent, not a fault: pd writes `build: ""` when no
    /// manifest ships beside it.
    pub fn from_api(info: &ApiInfo) -> (Self, Vec<String>) {
        let mut dropped = Vec::new();
        let mut hash = |key: &str, v: &str| -> Option<String> {
            if v.is_empty() {
                None
            } else if is_hash(v) {
                Some(v.to_owned())
            } else {
                dropped.push(format!("{key}: not 64 lowercase hex ({} chars)", v.len()));
                None
            }
        };
        let build = hash("build", &info.build);
        let modset = hash("modset", &info.modset);
        let channel = match info.channel.as_str() {
            "" => None,
            c if CHANNELS.contains(&c) => Some(c.to_owned()),
            c => {
                dropped.push(format!("channel: {c:?} is not stable, test or unpublished"));
                None
            }
        };
        let label: String = info
            .build_label
            .chars()
            .filter(|c| !c.is_control())
            .take(LABEL_MAX)
            .collect();
        if label.chars().count() < info.build_label.chars().count() {
            dropped.push(format!(
                "build_label: control characters removed or cut to {LABEL_MAX} characters"
            ));
        }
        let label = label.trim().to_owned();
        let rec = BuildRecord {
            build,
            build_label: (!label.is_empty()).then_some(label),
            channel,
            modset,
        };
        (rec, dropped)
    }

    /// Nothing to say: an older pd, or every value dropped.
    pub fn is_empty(&self) -> bool {
        *self == BuildRecord::default()
    }

    /// The record as the PDS stores it.
    pub fn to_value(&self, updated_at: chrono::DateTime<chrono::Utc>) -> Value {
        let mut m = Map::new();
        m.insert("$type".into(), json!(COLLECTION));
        for (k, v) in [
            ("build", &self.build),
            ("build_label", &self.build_label),
            ("channel", &self.channel),
            ("modset", &self.modset),
        ] {
            if let Some(v) = v {
                m.insert(k.into(), json!(v));
            }
        }
        m.insert(
            "updated_at".into(),
            json!(updated_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        );
        Value::Object(m)
    }
}

/// Where and as whom the record is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writer {
    /// The operator's PDS, e.g. `https://pds.example`.
    pub pds_url: String,
    /// The operator's handle or DID.
    pub handle: String,
    /// A file holding an app password.
    pub password_file: PathBuf,
}

impl Writer {
    fn password(&self) -> anyhow::Result<String> {
        let text = std::fs::read_to_string(&self.password_file)
            .with_context(|| format!("reading {}", self.password_file.display()))?;
        let pw = text.trim().to_owned();
        if pw.is_empty() {
            bail!("{} is empty", self.password_file.display());
        }
        Ok(pw)
    }

    fn xrpc(&self, method: &str) -> String {
        format!("{}/xrpc/{method}", self.pds_url.trim_end_matches('/'))
    }

    /// Sign in and put the record under `rkey`. A fresh session per write:
    /// writes come once per pd start, so there is no token to keep fresh.
    pub async fn put(
        &self,
        client: &reqwest::Client,
        rkey: &str,
        record: &Value,
    ) -> anyhow::Result<String> {
        let res = client
            .post(self.xrpc("com.atproto.server.createSession"))
            .json(&json!({ "identifier": self.handle, "password": self.password()? }))
            .send()
            .await
            .context("createSession")?;
        let status = res.status();
        if !status.is_success() {
            bail!("createSession: {status} {}", error_name(res).await);
        }
        let session: Value = res.json().await.context("createSession reply")?;
        let (Some(jwt), Some(did)) = (
            session.get("accessJwt").and_then(Value::as_str),
            session.get("did").and_then(Value::as_str),
        ) else {
            bail!("createSession: reply has no accessJwt or did");
        };
        let res = client
            .post(self.xrpc("com.atproto.repo.putRecord"))
            .bearer_auth(jwt)
            .json(&json!({ "repo": did, "collection": COLLECTION, "rkey": rkey, "record": record }))
            .send()
            .await
            .context("putRecord")?;
        let status = res.status();
        if !status.is_success() {
            bail!("putRecord: {status} {}", error_name(res).await);
        }
        let put: Value = res.json().await.unwrap_or(Value::Null);
        Ok(put
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or("(no uri in reply)")
            .to_owned())
    }
}

/// The XRPC error's name and message, never the request.
async fn error_name(res: reqwest::Response) -> String {
    let v: Value = res.json().await.unwrap_or(Value::Null);
    let e = v.get("error").and_then(Value::as_str).unwrap_or("");
    let m = v.get("message").and_then(Value::as_str).unwrap_or("");
    format!("{e} {m}").trim().to_owned()
}

/// What `run` remembers of the last write: pd's pid and what it said.
type Written = (u32, BuildRecord);

/// Read api.json and decide what to write. `None`: nothing to do yet.
fn next(api_json: &Path, last: Option<&Written>) -> Option<(Written, Vec<String>)> {
    let info = ApiInfo::load(api_json).ok()?;
    let (rec, dropped) = BuildRecord::from_api(&info);
    let now = (info.pid, rec);
    if last == Some(&now) {
        return None;
    }
    Some((now, dropped))
}

/// Write the record when pd starts and each time it restarts, until stopped.
pub async fn run(writer: Writer, rkey: String, api_json: PathBuf, mut stop: watch::Receiver<bool>) {
    let client = match crate::directory::http_client() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("record: no HTTP client ({e:#}); the build record is not written");
            return;
        }
    };
    tracing::info!(
        "record: writing {COLLECTION}/{rkey} to {} as {} when pd starts",
        writer.pds_url,
        writer.handle
    );
    let mut last: Option<Written> = None;
    let mut wait = Duration::ZERO;
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(wait) => {}
        }
        wait = POLL;
        let Some((now, dropped)) = next(&api_json, last.as_ref()) else {
            continue;
        };
        for d in &dropped {
            tracing::warn!("record: pd's api.json {d}; left out of the record");
        }
        if now.1.is_empty() {
            tracing::info!("record: pd (pid {}) says no build; nothing written", now.0);
            last = Some(now);
            continue;
        }
        match writer
            .put(&client, &rkey, &now.1.to_value(chrono::Utc::now()))
            .await
        {
            Ok(uri) => {
                tracing::info!(
                    "record: wrote {uri} (build {:?}, channel {:?}, pid {})",
                    now.1.build,
                    now.1.channel,
                    now.0
                );
                last = Some(now);
            }
            Err(e) => {
                tracing::warn!(
                    "record: write failed ({e:#}); trying again in {}s",
                    RETRY.as_secs()
                );
                wait = RETRY;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H1: &str = "93ef275f90bb97927e040a61213fcc12e647cc00e66a62939252050f86454b8c";
    const H2: &str = "0000000000000000000000000000000000000000000000000000000000000abc";

    fn api(build: &str, label: &str, channel: &str, modset: &str) -> ApiInfo {
        ApiInfo {
            port: 1,
            token: "T".into(),
            pid: 7,
            proto: 105,
            build: build.into(),
            build_label: label.into(),
            channel: channel.into(),
            modset: modset.into(),
        }
    }

    #[test]
    fn a_good_api_json_is_copied() {
        let (r, dropped) = BuildRecord::from_api(&api(H2, "v0.4.0", "stable", H1));
        assert!(dropped.is_empty(), "{dropped:?}");
        assert_eq!(r.build.as_deref(), Some(H2));
        assert_eq!(r.build_label.as_deref(), Some("v0.4.0"));
        assert_eq!(r.channel.as_deref(), Some("stable"));
        assert_eq!(r.modset.as_deref(), Some(H1));
    }

    #[test]
    fn an_unpublished_build_has_no_bundle_id() {
        // what pd wrote on the Mac, Dec 17: no manifest beside the binary
        let (r, dropped) = BuildRecord::from_api(&api("", "a9592440e-dirty", "unpublished", H1));
        assert!(dropped.is_empty());
        assert_eq!(r.build, None);
        let v = r.to_value(chrono::Utc::now());
        assert!(v.get("build").is_none());
        assert_eq!(v["$type"], COLLECTION);
        assert_eq!(v["channel"], "unpublished");
        assert_eq!(v["modset"], H1);
    }

    #[test]
    fn an_older_pd_says_nothing() {
        let (r, dropped) = BuildRecord::from_api(&api("", "", "", ""));
        assert!(dropped.is_empty());
        assert!(r.is_empty());
        // and api.json without the keys at all still loads
        let info: ApiInfo =
            serde_json::from_str(r#"{"port":1,"token":"T","pid":2,"proto":98}"#).unwrap();
        assert!(BuildRecord::from_api(&info).0.is_empty());
    }

    #[test]
    fn bad_values_are_dropped_not_written() {
        let upper = H1.to_ascii_uppercase();
        let (r, dropped) = BuildRecord::from_api(&api(&upper, "ok", "nightly", "abc"));
        assert_eq!(r.build, None);
        assert_eq!(r.channel, None);
        assert_eq!(r.modset, None);
        assert_eq!(r.build_label.as_deref(), Some("ok"));
        assert_eq!(dropped.len(), 3, "{dropped:?}");
    }

    #[test]
    fn a_label_is_cleaned_and_capped() {
        let long = format!("v1\n{}", "x".repeat(100));
        let (r, dropped) = BuildRecord::from_api(&api("", &long, "", ""));
        let l = r.build_label.unwrap();
        assert!(!l.contains('\n'));
        assert_eq!(l.chars().count(), LABEL_MAX);
        assert_eq!(dropped.len(), 1);
    }

    #[test]
    fn a_restart_is_a_new_write_and_a_repeat_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("api.json");
        assert!(next(&p, None).is_none(), "no api.json yet: nothing to do");
        let mut a = api("", "l", "unpublished", H1);
        std::fs::write(&p, serde_json::to_string(&a).unwrap()).unwrap();
        let (first, _) = next(&p, None).unwrap();
        assert!(next(&p, Some(&first)).is_none());
        a.pid = 8;
        std::fs::write(&p, serde_json::to_string(&a).unwrap()).unwrap();
        assert!(next(&p, Some(&first)).is_some());
    }

    #[tokio::test]
    async fn signs_in_and_puts_the_record() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let pw = dir.path().join("app-password");
        std::fs::write(&pw, "abcd-efgh-ijkl-mnop\n").unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        // a PDS that answers the two calls and keeps what it was sent
        let seen = tokio::spawn(async move {
            let mut got = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // read until the body named by Content-Length has arrived
                loop {
                    let n = s.read(&mut chunk).await.unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(at) = text.find("\r\n\r\n") {
                        let len = text[..at]
                            .lines()
                            .find_map(|l| {
                                let l = l.to_ascii_lowercase();
                                l.strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if buf.len() >= at + 4 + len {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let req = String::from_utf8_lossy(&buf).to_string();
                let body = if req.starts_with("POST /xrpc/com.atproto.server.createSession") {
                    r#"{"accessJwt":"JWT","refreshJwt":"R","did":"did:plc:op","handle":"ops.test"}"#
                } else {
                    r#"{"uri":"at://did:plc:op/institute.baeddel.net.build/lobby","cid":"c"}"#
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                s.write_all(head.as_bytes()).await.unwrap();
                s.write_all(body.as_bytes()).await.unwrap();
                got.push(req);
            }
            got
        });
        let w = Writer {
            pds_url: format!("{base}/"),
            handle: "ops.test".into(),
            password_file: pw,
        };
        let (rec, _) = BuildRecord::from_api(&api("", "a9592440e-dirty", "unpublished", H1));
        let client = reqwest::Client::new();
        let uri = w
            .put(&client, "lobby", &rec.to_value(chrono::Utc::now()))
            .await
            .unwrap();
        assert_eq!(uri, "at://did:plc:op/institute.baeddel.net.build/lobby");
        let got = seen.await.unwrap();
        assert!(
            got[0].contains(r#""password":"abcd-efgh-ijkl-mnop""#),
            "newline trimmed"
        );
        let put = &got[1];
        assert!(put.starts_with("POST /xrpc/com.atproto.repo.putRecord"));
        assert!(put
            .to_ascii_lowercase()
            .contains("authorization: bearer jwt"));
        let body: Value = serde_json::from_str(&put[put.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(body["repo"], "did:plc:op");
        assert_eq!(body["collection"], COLLECTION);
        assert_eq!(body["rkey"], "lobby");
        assert_eq!(body["record"]["modset"], H1);
        assert!(body["record"].get("build").is_none());
    }

    #[tokio::test]
    async fn a_refused_sign_in_says_why_without_the_password() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let pw = dir.path().join("app-password");
        std::fs::write(&pw, "secret-pw").unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await.unwrap();
            let body =
                r#"{"error":"AuthenticationRequired","message":"Invalid identifier or password"}"#;
            let head = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            s.write_all(head.as_bytes()).await.unwrap();
            s.write_all(body.as_bytes()).await.unwrap();
        });
        let w = Writer {
            pds_url: base,
            handle: "ops.test".into(),
            password_file: pw,
        };
        let rec = BuildRecord {
            modset: Some(H1.into()),
            ..Default::default()
        };
        let err = w
            .put(
                &reqwest::Client::new(),
                "lobby",
                &rec.to_value(chrono::Utc::now()),
            )
            .await
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("401") && msg.contains("AuthenticationRequired"),
            "{msg}"
        );
        assert!(!msg.contains("secret-pw"));
    }
}
