//! The intercom: pd's local-only UDP API port (board `c-net-api-port` #510).
//!
//! The pd side is `port/src/net/netapi.c` in fojo-net. The grammar both ends
//! speak:
//!
//! - pd writes `api.json` `{port, token, pid, proto, build, build_label,
//!   channel, modset}` (mode 0600) in its run dir at startup. The last four
//!   say which build it is (fojo-net netbuild.c); an older pd writes none.
//! - in: one datagram per command, `<token> <id> <console line>`; the line
//!   runs through `netConsoleExec` with the API as its origin, gated by
//!   `Api.Allow`.
//! - out: one JSON datagram `{"id":<id>,"ok":<bool>,"text":"…"}`.
//! - `subscribe` registers the sender for events on a ~30 s lease; events
//!   are JSON datagrams with an `"event"` field and no `"id"`.
//! - `verdict <joinid> accept|deny [account:<x>] [owns-uuid] [reason…]`
//!   answers a `join` event.
//!
//! Everything about framing lives in this module so a ruling that changes
//! the grammar changes one file.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::UdpSocket;

/// Contents of pd's `api.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiInfo {
    pub port: u16,
    pub token: String,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub proto: u32,
    /// Bundle id, 64 hex; empty when no manifest.json ships beside pd.
    #[serde(default)]
    pub build: String,
    /// Tag or commit, for people.
    #[serde(default)]
    pub build_label: String,
    /// "stable", "test" or "unpublished".
    #[serde(default)]
    pub channel: String,
    /// Ordered mod set id, 64 hex.
    #[serde(default)]
    pub modset: String,
}

impl ApiInfo {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }
}

/// A reply to a command.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    #[serde(default)]
    pub text: String,
}

/// An event pushed to a subscriber. Only the fields every event shares are
/// typed; the rest stays in `rest` for the caller to pick through.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Event {
    pub event: String,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// Either kind of datagram pd sends back.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Reply(Reply),
    Event(Event),
}

#[derive(Debug, Error)]
pub enum IntercomError {
    #[error("no reply from pd after {0} tries")]
    NoReply(u32),
    #[error("pd refused: {0}")]
    Refused(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Max datagram we will send or accept. Proposed cap is "a few KB".
pub const MAX_DATAGRAM: usize = 4096;

pub struct Intercom {
    sock: UdpSocket,
    token: String,
    next_id: AtomicU64,
    pub retries: u32,
    pub timeout: Duration,
}

impl Intercom {
    /// Bind an ephemeral loopback socket and point it at pd.
    pub async fn connect(info: &ApiInfo) -> Result<Self, IntercomError> {
        let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        sock.connect(SocketAddr::from((Ipv4Addr::LOCALHOST, info.port)))
            .await?;
        Ok(Self {
            sock,
            token: info.token.clone(),
            next_id: AtomicU64::new(1),
            retries: 3,
            timeout: Duration::from_millis(500),
        })
    }

    /// Frame a command the way pd expects. Public so tests and the pd side
    /// can agree on bytes.
    pub fn frame(token: &str, id: u64, line: &str) -> String {
        format!("{token} {id} {line}")
    }

    /// Parse one datagram from pd.
    pub fn parse_incoming(bytes: &[u8]) -> Result<Incoming, IntercomError> {
        let v: serde_json::Value = serde_json::from_slice(bytes)?;
        if v.get("event").is_some() {
            Ok(Incoming::Event(serde_json::from_value(v)?))
        } else {
            Ok(Incoming::Reply(serde_json::from_value(v)?))
        }
    }

    /// Send one console line and wait for its reply, retrying on silence.
    /// Events that arrive while waiting are returned to the caller via the
    /// `events` sink so they are not lost.
    pub async fn exec(
        &self,
        line: &str,
        mut events: Option<&mut Vec<Event>>,
    ) -> Result<Reply, IntercomError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = Self::frame(&self.token, id, line);
        if msg.len() > MAX_DATAGRAM {
            return Err(IntercomError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "command too long",
            )));
        }
        let mut buf = vec![0u8; MAX_DATAGRAM];
        for _attempt in 0..self.retries {
            self.sock.send(msg.as_bytes()).await?;
            let deadline = tokio::time::Instant::now() + self.timeout;
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(remaining, self.sock.recv(&mut buf)).await {
                    Ok(Ok(n)) => match Self::parse_incoming(&buf[..n]) {
                        Ok(Incoming::Reply(r)) if r.id == id => {
                            return if r.ok {
                                Ok(r)
                            } else {
                                Err(IntercomError::Refused(r.text))
                            };
                        }
                        Ok(Incoming::Reply(_)) => continue, // stale id from an earlier retry
                        Ok(Incoming::Event(e)) => {
                            if let Some(sink) = events.as_deref_mut() {
                                sink.push(e);
                            }
                        }
                        Err(e) => tracing::warn!("intercom: unparseable datagram: {e}"),
                    },
                    Ok(Err(e)) => return Err(e.into()),
                    Err(_) => break,
                }
            }
        }
        Err(IntercomError::NoReply(self.retries))
    }

    /// Register for events. Call again before the lease runs out. Events
    /// that land while waiting for the reply go to `events`, so a `join`
    /// that races the re-subscribe is not lost.
    pub async fn subscribe(&self, events: Option<&mut Vec<Event>>) -> Result<Reply, IntercomError> {
        self.exec("subscribe", events).await
    }

    /// Build the verdict line. Public so the grammar lives in one place.
    pub fn verdict_line(
        join_id: u64,
        accept: bool,
        account: Option<&str>,
        owns_uuid: bool,
        reason: Option<&str>,
    ) -> String {
        let mut line = format!(
            "verdict {join_id} {}",
            if accept { "accept" } else { "deny" }
        );
        if let Some(a) = account {
            line.push_str(" account:");
            line.push_str(a);
        }
        if owns_uuid {
            line.push_str(" owns-uuid");
        }
        if let Some(r) = reason {
            line.push(' ');
            line.push_str(r);
        }
        line
    }

    /// Wait for the next datagram. Replies to nobody (stale ids) are
    /// dropped; events are returned.
    pub async fn next_event(&self, wait: Duration) -> Result<Option<Event>, IntercomError> {
        let mut buf = vec![0u8; MAX_DATAGRAM];
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            match tokio::time::timeout(remaining, self.sock.recv(&mut buf)).await {
                Ok(Ok(n)) => match Self::parse_incoming(&buf[..n]) {
                    Ok(Incoming::Event(e)) => return Ok(Some(e)),
                    Ok(Incoming::Reply(_)) => continue,
                    Err(e) => tracing::warn!("intercom: unparseable datagram: {e}"),
                },
                Ok(Err(e)) => return Err(e.into()),
                Err(_) => return Ok(None),
            }
        }
    }

    /// Answer a join event. Events that arrive meanwhile go to `events`.
    pub async fn verdict(
        &self,
        join_id: u64,
        accept: bool,
        account: Option<&str>,
        owns_uuid: bool,
        reason: Option<&str>,
        events: Option<&mut Vec<Event>>,
    ) -> Result<Reply, IntercomError> {
        let line = Self::verdict_line(join_id, accept, account, owns_uuid, reason);
        self.exec(&line, events).await
    }
}

/// The one event the sidecar must answer. Field names are the contract
/// with the pd side; change them here and there together.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct JoinEvent {
    pub joinid: u64,
    #[serde(default)]
    pub ticket: Option<String>,
    #[serde(default)]
    pub uuid: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl Event {
    /// Interpret this event as a join request, if it is one.
    pub fn as_join(&self) -> Option<JoinEvent> {
        if self.event != "join" {
            return None;
        }
        serde_json::from_value(serde_json::Value::Object(self.rest.clone())).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_shape() {
        assert_eq!(
            Intercom::frame("tok", 7, "captain standing reload"),
            "tok 7 captain standing reload"
        );
    }

    #[test]
    fn parses_reply_and_event() {
        let r = Intercom::parse_incoming(br#"{"id":3,"ok":true,"text":"reloaded 2"}"#).unwrap();
        assert_eq!(
            r,
            Incoming::Reply(Reply {
                id: 3,
                ok: true,
                text: "reloaded 2".into()
            })
        );
        let e = Intercom::parse_incoming(br#"{"event":"join","joinid":9,"ticket":"x"}"#).unwrap();
        match e {
            Incoming::Event(e) => {
                assert_eq!(e.event, "join");
                assert_eq!(e.rest["joinid"], 9);
                let j = e.as_join().unwrap();
                assert_eq!(j.joinid, 9);
                assert_eq!(j.ticket.as_deref(), Some("x"));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn verdict_line_shape() {
        assert_eq!(
            Intercom::verdict_line(9, true, Some("did:plc:a"), true, None),
            "verdict 9 accept account:did:plc:a owns-uuid"
        );
        assert_eq!(
            Intercom::verdict_line(9, false, None, false, Some("no ticket")),
            "verdict 9 deny no ticket"
        );
    }

    #[tokio::test]
    async fn exec_roundtrip_against_fake_pd() {
        let pd = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = pd.local_addr().unwrap().port();
        let info = ApiInfo {
            port,
            token: "T".into(),
            pid: 0,
            proto: 93,
            ..Default::default()
        };
        let ic = Intercom::connect(&info).await.unwrap();
        let server = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            let (n, from) = pd.recv_from(&mut buf).await.unwrap();
            let msg = std::str::from_utf8(&buf[..n]).unwrap().to_string();
            let mut parts = msg.splitn(3, ' ');
            assert_eq!(parts.next(), Some("T"));
            let id: u64 = parts.next().unwrap().parse().unwrap();
            let line = parts.next().unwrap().to_string();
            // an event first, then the reply
            pd.send_to(br#"{"event":"ping"}"#, from).await.unwrap();
            let reply = format!(r#"{{"id":{id},"ok":true,"text":"ran {line}"}}"#);
            pd.send_to(reply.as_bytes(), from).await.unwrap();
        });
        let mut ev = Vec::new();
        let r = ic
            .exec("captain standing reload", Some(&mut ev))
            .await
            .unwrap();
        assert_eq!(r.text, "ran captain standing reload");
        assert_eq!(ev.len(), 1);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn exec_times_out_when_pd_silent() {
        let pd = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = pd.local_addr().unwrap().port();
        let info = ApiInfo {
            port,
            token: "T".into(),
            pid: 0,
            proto: 93,
            ..Default::default()
        };
        let mut ic = Intercom::connect(&info).await.unwrap();
        ic.timeout = Duration::from_millis(20);
        ic.retries = 2;
        assert!(matches!(
            ic.exec("x", None).await,
            Err(IntercomError::NoReply(2))
        ));
    }
}
