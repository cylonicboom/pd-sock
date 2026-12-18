//! The HTTP surface.
//!
//! - `GET /oauth-client-metadata.json`  the atproto client registration
//! - `GET /login?handle=…&port=…[&state=…][&key=…]`  start a sign-in;
//!   `key` is the helper's device public key, and gets a pass bound to it
//! - `GET /callback`  the authorization server sends the browser back here
//! - `POST /device/start` (`key=`)  the helper opens a sign-in by code
//!   (`crate::device`); `GET /go` is where a person types that code, on any
//!   browser; `POST /device/poll` (`device_code=`) is the helper collecting
//! - `GET /pubkey`  verifying key PEM; sidecars pin it
//! - `GET /healthz`
//!
//! A pass goes only to the loopback redirect or to the device that polls
//! with its secret code, never onto a page: the page
//! path is for a person copying a ticket by hand, and a pass is useless
//! without the key file that asked for it.
//!
//! Tickets are never logged. Error messages shown to the browser and
//! written to the log never contain one either.

use crate::config::{Config, CALLBACK_PATH, METADATA_PATH};
use crate::device::{self, CodeError, Granted, Grants, Poll};
use crate::oauth::{self, LoginInput, Oauth};
use anyhow::Context;
use atrium_api::agent::SessionManager;
use atrium_common::store::Store;
use atrium_oauth::{AuthorizeOptions, CallbackParams};
use axum::extract::{Form, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::Router;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use sockcore::pass::{self, Pass};
use sockcore::ticket::{keys, Ticket};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// A login that has gone to the authorization server and not come back.
struct Pending {
    input: LoginInput,
    port: Option<u16>,
    player_state: Option<String>,
    /// The device key the helper put in the login URL, already parsed.
    device_key: Option<ed25519_dalek::VerifyingKey>,
    /// A sign-in by code: the grant (its device code) the result is parked
    /// in, instead of going to a loopback port or onto the page.
    grant: Option<String>,
    started: Instant,
}

const PENDING_TTL: Duration = Duration::from_secs(600);
const MAX_STATE_LEN: usize = 512;

pub struct App {
    pub cfg: Config,
    pub key: SigningKey,
    pub pubkey_pem: String,
    pub oauth: Arc<Oauth>,
    pending: Mutex<HashMap<String, Pending>>,
    grants: Mutex<Grants>,
}

impl App {
    pub fn new(cfg: Config, key: SigningKey) -> anyhow::Result<Self> {
        let pubkey_pem = keys::verifying_pem(&key.verifying_key())?;
        let oauth = Arc::new(oauth::build(&cfg)?);
        // the first App names the pages; a process runs one deployment
        let _ = PAGE_NAME.set(cfg.client_name.clone());
        Ok(Self {
            cfg,
            key,
            pubkey_pem,
            oauth,
            pending: Mutex::new(HashMap::new()),
            grants: Mutex::new(Grants::default()),
        })
    }

    /// Issue a ticket for a DID that has just proven itself. The only place
    /// a ticket is minted.
    pub fn issue(&self, did: &str, handle: Option<String>) -> String {
        Ticket::new(did, handle, self.cfg.ticket_ttl()).sign(self.cfg.wire(), &self.key)
    }

    /// Issue a pass for a DID that has just proven itself, bound to the
    /// device key that rode this login. `None` when passes are off. The
    /// only place a pass is minted.
    pub fn issue_pass(
        &self,
        did: &str,
        handle: Option<String>,
        device: &ed25519_dalek::VerifyingKey,
    ) -> Option<String> {
        let ttl = self.cfg.pass_ttl()?;
        Some(Pass::new(did, handle, device, ttl).sign(self.cfg.wire(), &self.key))
    }

    pub fn metadata_doc(&self) -> serde_json::Value {
        oauth::metadata_doc(&self.cfg, &self.oauth.client.client_metadata)
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route(METADATA_PATH, get(metadata))
        .route("/login", get(login))
        .route(CALLBACK_PATH, get(callback))
        .route("/device/start", post(device_start))
        .route("/device/poll", post(device_poll))
        .route("/go", get(go))
        .route("/pubkey", get(pubkey))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(app)
}

/// An error page. The text is shown to the player and logged at warn;
/// keep both free of secrets.
struct AppError(StatusCode, String);

impl AppError {
    fn bad(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
    fn upstream(what: &str, e: impl std::fmt::Display) -> Self {
        Self(StatusCode::BAD_GATEWAY, format!("{what}: {e:#}"))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        tracing::warn!(status = %self.0, "{}", self.1);
        let body = page(&format!("<h1>Sign-in failed</h1><p>{}</p>", esc(&self.1)));
        (self.0, Html(body)).into_response()
    }
}

async fn metadata(State(app): State<Arc<App>>) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        app.metadata_doc().to_string(),
    )
        .into_response()
}

async fn pubkey(State(app): State<Arc<App>>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        app.pubkey_pem.clone(),
    )
        .into_response()
}

#[derive(Deserialize)]
struct LoginQuery {
    handle: Option<String>,
    port: Option<u16>,
    state: Option<String>,
    key: Option<String>,
}

async fn login(
    State(app): State<Arc<App>>,
    Query(q): Query<LoginQuery>,
) -> Result<Redirect, AppError> {
    let Some(raw) = q.handle.filter(|h| !h.trim().is_empty()) else {
        return Err(AppError::bad(
            "missing ?handle= (a handle, a DID, or your PDS URL)",
        ));
    };
    let input = LoginInput::parse(&raw)
        .map_err(|e| AppError::bad(format!("{raw:?} is not a handle or DID: {e}")))?;
    if q.port == Some(0) {
        return Err(AppError::bad("port must be 1-65535"));
    }
    if q.state.as_ref().is_some_and(|s| s.len() > MAX_STATE_LEN) {
        return Err(AppError::bad("state too long"));
    }

    // A device key only makes sense with a loopback port to send the
    // pass back to; refuse a malformed one here, before the browser leaves.
    let device_key = match q.key.as_deref().filter(|k| !k.is_empty()) {
        None => None,
        Some(_) if q.port.is_none() => {
            return Err(AppError::bad(
                "key needs port (a pass only goes to the helper)",
            ));
        }
        Some(k) => Some(
            pass::key_from_text(k).map_err(|_| AppError::bad("key is not a device public key"))?,
        ),
    };

    let url = begin(
        &app,
        Pending {
            input,
            port: q.port,
            player_state: q.state,
            device_key,
            grant: None,
            started: Instant::now(),
        },
    )
    .await?;
    tracing::info!(login = %raw, port = ?q.port, "sign-in started");
    Ok(Redirect::to(&url))
}

/// Send a sign-in to the authorization server: remember what it is for,
/// and return the URL the browser goes to next.
async fn begin(app: &Arc<App>, pending: Pending) -> Result<String, AppError> {
    // Our own handle on this login rides along as atrium's app_state and
    // comes back out of callback(). It is random, so it is not guessable.
    let mut id = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut id);
    let login_id = B64.encode(id);

    let oauth = Arc::clone(&app.oauth);
    let who = pending.input.as_str().to_string();
    let opts = AuthorizeOptions {
        state: Some(login_id.clone()),
        ..Default::default()
    };
    // Spawned so an atrium `todo!()` (it has one on the no-PAR path)
    // surfaces as an error page instead of killing the connection task.
    let url = tokio::spawn(async move { oauth.client.authorize(who, opts).await })
        .await
        .map_err(|_| {
            AppError(
                StatusCode::BAD_GATEWAY,
                "authorization server could not be used".into(),
            )
        })?
        .map_err(|e| AppError::upstream("could not start sign-in", e))?;

    let mut map = app.pending.lock().await;
    map.retain(|_, p| p.started.elapsed() < PENDING_TTL);
    map.insert(login_id, pending);
    Ok(url)
}

// ---- sign-in by code (crate::device) ---------------------------------------

#[derive(Deserialize)]
struct DeviceStartForm {
    key: String,
}

/// The helper opens a grant for its device key and gets the two codes.
async fn device_start(
    State(app): State<Arc<App>>,
    Form(f): Form<DeviceStartForm>,
) -> Result<Response, AppError> {
    if app.cfg.pass_ttl().is_none() {
        return Err(AppError::bad("this auth issues no passes"));
    }
    let key =
        pass::key_from_text(&f.key).map_err(|_| AppError::bad("key is not a device public key"))?;
    let Some((device_code, user_code)) = app.grants.lock().await.start(key) else {
        return Err(AppError(
            StatusCode::SERVICE_UNAVAILABLE,
            "too many sign-ins waiting; try again in a few minutes".into(),
        ));
    };
    let base = app.cfg.public_url().trim_end_matches('/').to_string();
    tracing::info!("sign-in by code opened");
    let body = serde_json::json!({
        "device_code": device_code,
        "user_code": device::display_code(&user_code),
        "verification_uri": format!("{base}/go"),
        "verification_uri_complete": format!("{base}/go?code={user_code}"),
        "expires_in": device::GRANT_TTL.as_secs(),
        "interval": device::POLL_INTERVAL_SECS,
    });
    Ok(json(StatusCode::OK, &body))
}

#[derive(Deserialize)]
struct DevicePollForm {
    device_code: String,
}

/// The helper collects. `pending` until a person has signed in; `granted`
/// exactly once, with the ticket and the pass; `gone` ever after.
async fn device_poll(State(app): State<Arc<App>>, Form(f): Form<DevicePollForm>) -> Response {
    let body = match app.grants.lock().await.poll(&f.device_code) {
        Poll::Pending => serde_json::json!({ "status": "pending" }),
        Poll::Gone => serde_json::json!({ "status": "gone" }),
        Poll::Granted(g) => {
            serde_json::json!({ "status": "granted", "ticket": g.ticket, "pass": g.pass })
        }
    };
    json(StatusCode::OK, &body)
}

fn json(status: StatusCode, body: &serde_json::Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body.to_string(),
    )
        .into_response()
}

#[derive(Deserialize)]
struct GoQuery {
    code: Option<String>,
    handle: Option<String>,
}

/// Where a person brings the code from their game's screen. With no handle
/// yet it is the form; with both, the sign-in starts.
async fn go(State(app): State<Arc<App>>, Query(q): Query<GoQuery>) -> Result<Response, AppError> {
    let code = q
        .code
        .as_deref()
        .map(device::normalize_code)
        .unwrap_or_default();
    let handle = q.handle.as_deref().map(str::trim).unwrap_or_default();
    if code.is_empty() || handle.is_empty() {
        return Ok(Html(go_form(&code, handle, None)).into_response());
    }
    let input = match LoginInput::parse(handle) {
        Ok(i) => i,
        Err(e) => {
            let why = format!("{handle:?} is not a handle or DID: {e}");
            return Ok(Html(go_form(&code, handle, Some(&why))).into_response());
        }
    };
    let (grant, key) = {
        let mut grants = app.grants.lock().await;
        match grants.claim(&code) {
            Ok(device_code) => {
                let key = grants.key_of(&device_code);
                (device_code, key)
            }
            Err(CodeError::Throttled) => {
                return Err(AppError(
                    StatusCode::TOO_MANY_REQUESTS,
                    "too many wrong codes just now; wait a minute and try again".into(),
                ));
            }
            Err(CodeError::Unknown) => {
                let why = "That code is not waiting for a sign-in. Codes last ten minutes: \
                           check the one on your game's screen, or start again there.";
                return Ok(Html(go_form("", handle, Some(why))).into_response());
            }
        }
    };
    let Some(key) = key else {
        return Err(AppError::bad(
            "that code has just been used; start again from the game",
        ));
    };
    let url = begin(
        &app,
        Pending {
            input,
            port: None,
            player_state: None,
            device_key: Some(key),
            grant: Some(grant),
            started: Instant::now(),
        },
    )
    .await?;
    tracing::info!(login = %handle, "sign-in by code started");
    Ok(Redirect::to(&url).into_response())
}

/// The page a person lands on with a code. The warning is the point of it:
/// a code only means something next to the screen that is showing it.
fn go_form(code: &str, handle: &str, problem: Option<&str>) -> String {
    let problem = problem
        .map(|p| format!("<p class=\"bad\">{}</p>", esc(p)))
        .unwrap_or_default();
    page(&format!(
        "<h1>Sign a game in</h1>\
         {problem}\
         <p>A game is waiting to be signed in with the code on its screen. \
         <strong>Only go on if that code is on your own game, in front of you, right now.</strong> \
         If someone sent you a code or a link to this page, stop: finishing would sign \
         <em>their</em> game in as you.</p>\
         <form method=\"get\" action=\"/go\">\
         <p><label>Code from the game<br>\
         <input name=\"code\" value=\"{}\" autocomplete=\"off\" autocapitalize=\"characters\" \
         spellcheck=\"false\" required style=\"font-size:1.6rem;letter-spacing:.15em;width:12ch\"></label></p>\
         <p><label>Your handle<br>\
         <input name=\"handle\" value=\"{}\" placeholder=\"you.bsky.social\" autocapitalize=\"none\" \
         autocorrect=\"off\" spellcheck=\"false\" required style=\"font-size:1.2rem;width:100%\"></label></p>\
         <p><button style=\"font-size:1.2rem\">Continue to sign in</button></p>\
         </form>\
         <p>You sign in with your own provider on the next page. This site never sees your password.</p>",
        esc(&device::display_code(code)),
        esc(handle),
    ))
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    iss: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

async fn callback(
    State(app): State<Arc<App>>,
    Query(q): Query<CallbackQuery>,
) -> Result<Response, AppError> {
    if let Some(err) = q.error {
        let desc = q.error_description.unwrap_or_default();
        return Err(AppError::bad(format!(
            "the authorization server said {err}: {desc}"
        )));
    }
    let Some(code) = q.code else {
        return Err(AppError::bad("missing code"));
    };
    let params = CallbackParams {
        code,
        state: q.state,
        iss: q.iss,
    };

    let oauth = Arc::clone(&app.oauth);
    let (session, app_state) = tokio::spawn(async move { oauth.client.callback(params).await })
        .await
        .map_err(|_| AppError(StatusCode::BAD_GATEWAY, "token exchange failed".into()))?
        .map_err(|e| match e {
            // bad/replayed/expired state, issuer mismatch: the request's fault
            atrium_oauth::Error::Callback(msg) => {
                AppError::bad(format!("could not finish sign-in: {msg}"))
            }
            e => AppError::upstream("could not finish sign-in", e),
        })?;
    let did = session
        .did()
        .await
        .ok_or_else(|| AppError::upstream("sign-in", "no DID in session"))?;
    drop(session);
    // We only ever wanted the DID. Throw the tokens away now.
    let _ = app.oauth.sessions.del(&did).await;

    let pending = {
        let mut map = app.pending.lock().await;
        app_state.and_then(|id| map.remove(&id))
    };
    let Some(pending) = pending else {
        return Err(AppError::bad(
            "this sign-in is unknown or has expired; start again from the game",
        ));
    };
    if pending.started.elapsed() > PENDING_TTL {
        return Err(AppError::bad(
            "this sign-in took too long; start again from the game",
        ));
    }

    let handle = oauth::confirm_identity(&app.oauth, &pending.input, &did)
        .await
        .map_err(|e| {
            AppError(
                StatusCode::FORBIDDEN,
                format!("identity check failed: {e:#}"),
            )
        })?;

    let ticket = app.issue(did.as_str(), handle.clone());
    tracing::info!(did = %did.as_str(), handle = ?handle, port = ?pending.port, "ticket issued");

    let pass = pending
        .device_key
        .as_ref()
        .and_then(|k| app.issue_pass(did.as_str(), handle.clone(), k));
    if pass.is_some() {
        tracing::info!(did = %did.as_str(), days = app.cfg.pass_ttl_days, "pass issued");
    }

    if let Some(grant) = &pending.grant {
        let who = handle.as_deref().unwrap_or(did.as_str());
        let parked = app
            .grants
            .lock()
            .await
            .fulfil(grant, Granted { ticket, pass });
        if !parked {
            return Err(AppError::bad(
                "the code ran out while you were signing in; start again from the game",
            ));
        }
        let body = page(&format!(
            "<h1>Signed in as {}</h1>\
             <p>Your game has it now and will let you in by itself. You can close this page.</p>",
            esc(who)
        ));
        return Ok(Html(body).into_response());
    }

    if let Some(port) = pending.port {
        let mut url = url::Url::parse(&format!("http://127.0.0.1:{port}/ticket"))
            .context("loopback url")
            .map_err(|e| AppError::upstream("internal", e))?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("ticket", &ticket);
            if let Some(p) = &pass {
                qp.append_pair("pass", p);
            }
            if let Some(s) = &pending.player_state {
                qp.append_pair("state", s);
            }
        }
        return Ok(Redirect::to(url.as_str()).into_response());
    }

    let who = handle.as_deref().unwrap_or(did.as_str());
    let body = page(&format!(
        "<h1>Signed in as {}</h1>\
         <p>Copy this ticket into the game. It is good for {} seconds.</p>\
         <pre id=\"t\">{}</pre>\
         <p><button onclick=\"navigator.clipboard.writeText(document.getElementById('t').textContent)\">copy</button></p>",
        esc(who),
        app.cfg.ticket_ttl_secs,
        esc(&ticket)
    ));
    Ok(Html(body).into_response())
}

/// `client_name`, for the pages' titles. Error pages have no `App` to ask.
static PAGE_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn page(body: &str) -> String {
    let name = PAGE_NAME.get().map(String::as_str).unwrap_or("");
    let title = if name.is_empty() {
        "Sign-in".to_string()
    } else {
        format!("{} sign-in", esc(name))
    };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title>\
         <style>body{{font-family:system-ui,sans-serif;max-width:40rem;margin:3rem auto;padding:0 1rem}}\
         pre{{white-space:pre-wrap;word-break:break-all;background:#eee;padding:1rem}}\
         .bad{{background:#fde8e8;padding:.75rem 1rem;border-left:.3rem solid #b00}}</style></head>\
         <body>{body}</body></html>"
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use chrono::Utc;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn app() -> Arc<App> {
        let mut cfg = Config {
            public_url: Some("https://auth.example.org".into()),
            ticket_ttl_secs: 30,
            ..Default::default()
        };
        cfg.validate().unwrap();
        Arc::new(App::new(cfg, keys::generate()).unwrap())
    }

    #[test]
    fn another_deployment_signs_with_its_own_prefixes() {
        let mut cfg = Config {
            public_url: Some("https://auth.example.org".into()),
            ticket_prefix: "sock1".into(),
            pass_prefix: "sockp1".into(),
            pass_proof_tag: "sock-pass-proof-v1".into(),
            ..Default::default()
        };
        cfg.validate().unwrap();
        let app = App::new(cfg, keys::generate()).unwrap();
        let mine = sockcore::Wire::new("sock1", "sockp1", "sock-pass-proof-v1").unwrap();
        let vk = app.key.verifying_key();
        let skew = chrono::Duration::seconds(5);

        let t = app.issue("did:plc:abc", None);
        assert!(t.starts_with("sock1."));
        Ticket::verify(&mine, &t, &vk, Utc::now(), skew).unwrap();
        assert!(Ticket::verify(&sockcore::Wire::FOJO, &t, &vk, Utc::now(), skew).is_err());

        let device = keys::generate();
        let p = app
            .issue_pass("did:plc:abc", None, &device.verifying_key())
            .unwrap();
        assert!(p.starts_with("sockp1."));
        let (n, s) = ([1u8; 32], [2u8; 32]);
        let token = pass::present(&mine, &p, &device, &n, &s);
        let ok = pass::Revoked::default();
        pass::verify_presented(&mine, &token, &vk, Utc::now(), skew, &n, &s, &ok).unwrap();
        // fojo's checker turns it away
        assert!(pass::verify_presented(
            &sockcore::Wire::FOJO,
            &token,
            &vk,
            Utc::now(),
            skew,
            &n,
            &s,
            &ok
        )
        .is_err());
    }

    #[test]
    fn bad_prefixes_stop_auth_starting() {
        let mut cfg = Config {
            public_url: Some("https://auth.example.org".into()),
            ticket_prefix: "same".into(),
            pass_prefix: "same".into(),
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
    }

    async fn get_text(r: Router, path: &str) -> (StatusCode, String, String) {
        let resp = r
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        (status, ct, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn ticket_issuance_verifies_with_served_pubkey() {
        let app = app();
        let ticket = app.issue("did:plc:abc", Some("someone.test".into()));
        let (status, ct, pem) = get_text(router(app.clone()), "/pubkey").await;
        assert_eq!(status, StatusCode::OK);
        assert!(ct.starts_with("text/plain"));
        let vk = keys::verifying_from_pem(&pem).unwrap();
        let t = Ticket::verify(
            &sockcore::Wire::FOJO,
            &ticket,
            &vk,
            Utc::now(),
            chrono::Duration::seconds(5),
        )
        .unwrap();
        assert_eq!(t.did, "did:plc:abc");
        assert_eq!(t.handle.as_deref(), Some("someone.test"));
        assert_eq!(t.exp - t.iat, chrono::Duration::seconds(30));
        // and not with someone else's key
        assert!(Ticket::verify(
            &sockcore::Wire::FOJO,
            &ticket,
            &keys::generate().verifying_key(),
            Utc::now(),
            chrono::Duration::zero()
        )
        .is_err());
    }

    #[tokio::test]
    async fn pass_issuance_binds_the_device_key() {
        let app = app();
        let device = keys::generate();
        let p = app
            .issue_pass("did:plc:abc", None, &device.verifying_key())
            .unwrap();
        let vk = app.key.verifying_key();
        let (n, s) = ([1u8; 32], [2u8; 32]);
        let token = pass::present(&sockcore::Wire::FOJO, &p, &device, &n, &s);
        let got = pass::verify_presented(
            &sockcore::Wire::FOJO,
            &token,
            &vk,
            Utc::now(),
            chrono::Duration::seconds(5),
            &n,
            &s,
            &pass::Revoked::default(),
        )
        .unwrap();
        assert_eq!(got.did, "did:plc:abc");
        assert_eq!(got.key, pass::key_text(&device.verifying_key()));
        assert_eq!(got.exp - got.iat, chrono::Duration::days(30));

        // passes off: none issued
        let mut cfg = Config {
            public_url: Some("https://auth.example.org".into()),
            pass_ttl_days: 0,
            ..Default::default()
        };
        cfg.validate().unwrap();
        let off = App::new(cfg, keys::generate()).unwrap();
        assert!(off
            .issue_pass("did:plc:abc", None, &device.verifying_key())
            .is_none());
    }

    async fn post_form(r: Router, path: &str, body: String) -> (StatusCode, serde_json::Value) {
        let resp = r
            .oneshot(
                Request::post(path)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, v)
    }

    #[tokio::test]
    async fn sign_in_by_code_from_start_to_collect() {
        let app = app();
        let device = keys::generate();
        let key = pass::key_text(&device.verifying_key());

        let (status, v) =
            post_form(router(app.clone()), "/device/start", format!("key={key}")).await;
        assert_eq!(status, StatusCode::OK);
        let device_code = v["device_code"].as_str().unwrap().to_string();
        let user_code = v["user_code"].as_str().unwrap().to_string();
        assert_eq!(user_code.len(), 9, "{user_code}");
        assert_eq!(v["verification_uri"], "https://auth.example.org/go");
        assert_eq!(
            v["verification_uri_complete"],
            format!(
                "https://auth.example.org/go?code={}",
                user_code.replace('-', "")
            )
        );
        assert_eq!(v["expires_in"], 600);

        // nobody has signed in: pending, as often as asked
        for _ in 0..2 {
            let (_, v) = post_form(
                router(app.clone()),
                "/device/poll",
                format!("device_code={device_code}"),
            )
            .await;
            assert_eq!(v["status"], "pending");
        }

        // the page a phone lands on: the code filled in, the warning, no secrets
        let (status, _, body) =
            get_text(router(app.clone()), &format!("/go?code={user_code}")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains(&format!("value=\"{user_code}\"")), "{body}");
        assert!(body.contains("Only go on if that code is on your own game"));
        assert!(!body.contains(&device_code));

        // a wrong code is turned back to the form, and says so
        let (status, _, body) = get_text(
            router(app.clone()),
            "/go?code=BBBB-BBBB&handle=someone.test",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("That code is not waiting"), "{body}");
        // a handle that is not one
        let (_, _, body) = get_text(
            router(app.clone()),
            &format!("/go?code={user_code}&handle=not%20a%20handle"),
        )
        .await;
        assert!(body.contains("is not a handle or DID"), "{body}");

        // what the callback does once the person has signed in: mint for
        // the grant's own key and park it there
        let (grant, grant_key) = {
            let mut g = app.grants.lock().await;
            let d = g.claim(&user_code).unwrap();
            let k = g.key_of(&d).unwrap();
            (d, k)
        };
        assert_eq!(grant, device_code);
        assert_eq!(grant_key, device.verifying_key());
        let ticket = app.issue("did:plc:abc", None);
        let pass_str = app.issue_pass("did:plc:abc", None, &grant_key);
        assert!(app.grants.lock().await.fulfil(
            &grant,
            Granted {
                ticket: ticket.clone(),
                pass: pass_str.clone(),
            }
        ));

        // the helper collects, once, and what it gets works with its key
        let (_, v) = post_form(
            router(app.clone()),
            "/device/poll",
            format!("device_code={device_code}"),
        )
        .await;
        assert_eq!(v["status"], "granted");
        assert_eq!(v["ticket"], ticket.as_str());
        let got = v["pass"].as_str().unwrap();
        let (n, s) = ([1u8; 32], [2u8; 32]);
        pass::verify_presented(
            &sockcore::Wire::FOJO,
            &pass::present(&sockcore::Wire::FOJO, got, &device, &n, &s),
            &app.key.verifying_key(),
            Utc::now(),
            chrono::Duration::seconds(5),
            &n,
            &s,
            &pass::Revoked::default(),
        )
        .unwrap();
        let (_, v) = post_form(
            router(app.clone()),
            "/device/poll",
            format!("device_code={device_code}"),
        )
        .await;
        assert_eq!(v["status"], "gone");
        // and the spent code no longer opens the form's way through
        let (_, _, body) = get_text(
            router(app.clone()),
            &format!("/go?code={user_code}&handle=someone.test"),
        )
        .await;
        assert!(body.contains("That code is not waiting"), "{body}");
    }

    #[tokio::test]
    async fn sign_in_by_code_refusals() {
        let app = app();
        let (status, _) = post_form(router(app.clone()), "/device/start", "key=nope".into()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, v) = post_form(
            router(app.clone()),
            "/device/poll",
            "device_code=nope".into(),
        )
        .await;
        assert_eq!(v["status"], "gone");
        // the bare page is the form
        let (status, _, body) = get_text(router(app.clone()), "/go").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("Code from the game"));
        // an auth with passes off opens no grants: a ticket alone would
        // mean coming back here every ten minutes
        let mut cfg = Config {
            public_url: Some("https://auth.example.org".into()),
            pass_ttl_days: 0,
            ..Default::default()
        };
        cfg.validate().unwrap();
        let off = Arc::new(App::new(cfg, keys::generate()).unwrap());
        let key = pass::key_text(&keys::generate().verifying_key());
        let (status, _) = post_form(router(off), "/device/start", format!("key={key}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn metadata_route_serves_json_doc() {
        let app = app();
        let (status, ct, body) = get_text(router(app), METADATA_PATH).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ct, "application/json");
        let doc: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            doc["client_id"],
            "https://auth.example.org/oauth-client-metadata.json"
        );
        assert_eq!(doc["dpop_bound_access_tokens"], true);
    }

    #[tokio::test]
    async fn login_rejects_bad_input_without_network() {
        let app = app();
        let (status, _, _) = get_text(router(app.clone()), "/login").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) =
            get_text(router(app.clone()), "/login?handle=not%20a%20handle&port=5").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // a device key that is not one, and one with nowhere to send the pass
        let (status, _, body) = get_text(
            router(app.clone()),
            "/login?handle=someone.test&port=5&key=nope",
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("device public key"), "{body}");
        let key = pass::key_text(&keys::generate().verifying_key());
        let (status, _, body) = get_text(
            router(app.clone()),
            &format!("/login?handle=someone.test&key={key}"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("key needs port"), "{body}");
        let (status, _, _) = get_text(router(app.clone()), "/callback?error=access_denied").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) = get_text(router(app), "/healthz").await;
        assert_eq!(status, StatusCode::OK);
    }
}
