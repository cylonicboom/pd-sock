//! The loopback listener `login` runs while the browser does the sign-in.
//!
//! auth finishes its OAuth dance and redirects the browser to
//! `http://127.0.0.1:<port>/ticket?ticket=<ticket>&state=<state>[&pass=<pass>]`. This
//! accepts exactly that one GET, checks `state` against the one we put in
//! the login URL, and hands the ticket back. Anything else gets a 404 or a
//! 403 and the listener keeps waiting; there is no framework here because
//! there is one route.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Most a request may be before we give up on it. The ticket is a few
/// hundred bytes; browsers add headers, not kilobytes.
const MAX_REQUEST: usize = 16 * 1024;

const PAGE_OK: &str = "<!doctype html><title>fojo</title><p>Signed in. You can close this tab and go back to the game.</p>";
const PAGE_BAD_STATE: &str = "<!doctype html><title>fojo</title><p>That sign-in did not match the one this helper started. Try again from the game.</p>";
const PAGE_NOT_FOUND: &str = "<!doctype html><title>fojo</title><p>Nothing here.</p>";

/// What the browser told us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callback {
    pub ticket: String,
    pub state: String,
    /// The pass for the device key we sent, when auth issues them.
    pub pass: Option<String>,
}

/// Parse the request line's target (`/ticket?ticket=…&state=…`). Returns
/// `Ok(None)` for a path that is not ours.
pub fn parse_target(target: &str) -> Result<Option<Callback>> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/ticket" {
        return Ok(None);
    }
    let q = parse_query(query);
    let ticket = q
        .get("ticket")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing ticket"))?;
    let state = q
        .get("state")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing state"))?;
    Ok(Some(Callback {
        ticket: ticket.clone(),
        state: state.clone(),
        pass: q.get("pass").filter(|s| !s.is_empty()).cloned(),
    }))
}

/// `a=1&b=x%20y` → map, percent-decoded, `+` as space. Last key wins.
pub fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match s
                    .get(i + 1..i + 3)
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Outcome of one accepted connection.
#[derive(Debug, PartialEq, Eq)]
enum Served {
    /// The sign-in we were waiting for.
    Ticket(Callback),
    /// Something else; keep listening.
    Ignored,
}

/// Read one HTTP request head from `stream`, answer it, and say what it was.
async fn serve_one(mut stream: TcpStream, expected_state: &str) -> Result<Served> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(anyhow!("connection closed before the request head ended"));
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.windows(2).any(|w| w == b"\n\n") {
            break;
        }
        if buf.len() > MAX_REQUEST {
            return Err(anyhow!("request head over {MAX_REQUEST} bytes"));
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let request_line = head.lines().next().unwrap_or("");
    let mut words = request_line.split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));

    let (status, body, served) = if method != "GET" {
        ("405 Method Not Allowed", PAGE_NOT_FOUND, Served::Ignored)
    } else {
        match parse_target(target) {
            Ok(Some(cb)) if cb.state == expected_state => ("200 OK", PAGE_OK, Served::Ticket(cb)),
            Ok(Some(cb)) => {
                tracing::warn!(got = %cb.state, "callback with the wrong state; ignoring");
                ("403 Forbidden", PAGE_BAD_STATE, Served::Ignored)
            }
            Ok(None) => ("404 Not Found", PAGE_NOT_FOUND, Served::Ignored),
            Err(e) => {
                tracing::warn!(error = %e, "bad /ticket callback; ignoring");
                ("400 Bad Request", PAGE_NOT_FOUND, Served::Ignored)
            }
        }
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    let _ = stream.shutdown().await;
    Ok(served)
}

/// Accept connections on `listener` until one delivers a ticket whose
/// state matches, or `timeout` passes.
pub async fn wait_for_ticket(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<Callback> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let accept = tokio::time::timeout_at(deadline, listener.accept()).await;
        let (stream, _peer) = match accept {
            Ok(r) => r.context("accepting on the callback port")?,
            Err(_) => {
                return Err(anyhow!(
                    "no sign-in arrived within {} seconds; run `fojo-helper login` again",
                    timeout.as_secs()
                ))
            }
        };
        // One request per connection; a slow or broken client must not
        // hold the whole login up past the deadline.
        match tokio::time::timeout_at(deadline, serve_one(stream, expected_state)).await {
            Ok(Ok(Served::Ticket(t))) => return Ok(t),
            Ok(Ok(Served::Ignored)) => continue,
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "dropped a callback connection");
                continue;
            }
            Err(_) => {
                return Err(anyhow!(
                    "no sign-in arrived within {} seconds; run `fojo-helper login` again",
                    timeout.as_secs()
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing() {
        let cb = parse_target("/ticket?ticket=fojo1.abc.def&state=s%20t")
            .unwrap()
            .unwrap();
        assert_eq!(
            cb,
            Callback {
                ticket: "fojo1.abc.def".into(),
                state: "s t".into(),
                pass: None,
            }
        );
        let cb = parse_target("/ticket?ticket=t&state=s&pass=fojop1.a.b")
            .unwrap()
            .unwrap();
        assert_eq!(cb.pass.as_deref(), Some("fojop1.a.b"));
        // an empty pass is no pass
        let cb = parse_target("/ticket?ticket=t&state=s&pass=")
            .unwrap()
            .unwrap();
        assert_eq!(cb.pass, None);
        assert_eq!(parse_target("/other?ticket=x&state=y").unwrap(), None);
        assert_eq!(parse_target("/").unwrap(), None);
        assert!(parse_target("/ticket?state=y").is_err());
        assert!(parse_target("/ticket?ticket=&state=y").is_err());
        assert!(parse_target("/ticket?ticket=x").is_err());
        assert_eq!(percent_decode("a%2Bb+c%zz"), "a+b c%zz");
        assert_eq!(percent_decode("%4"), "%4");
    }

    async fn hit(port: u16, request: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(request.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[tokio::test]
    async fn listener_checks_state_then_takes_ticket() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiter = tokio::spawn(async move {
            wait_for_ticket(listener, "good", Duration::from_secs(10)).await
        });

        let r = hit(port, "GET /favicon.ico HTTP/1.1\r\nHost: x\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 404"));
        let r = hit(
            port,
            "GET /ticket?ticket=stolen&state=evil HTTP/1.1\r\nHost: x\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 403"));
        let r = hit(
            port,
            "POST /ticket?ticket=t&state=good HTTP/1.1\r\nHost: x\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 405"));
        let r = hit(
            port,
            "GET /ticket?ticket=fojo1.p.s&state=good&pass=fojop1.p.s HTTP/1.1\r\nHost: x\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.contains("close this tab"));

        let cb = waiter.await.unwrap().unwrap();
        assert_eq!(cb.ticket, "fojo1.p.s");
        assert_eq!(cb.pass.as_deref(), Some("fojop1.p.s"));
    }

    #[tokio::test]
    async fn listener_times_out() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let err = wait_for_ticket(listener, "s", Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("no sign-in arrived"), "{err}");
    }
}
