//! The atproto OAuth client, built on `atrium-oauth`, plus the glue atrium
//! leaves to the application: an HTTP client, a DNS TXT resolver for
//! handles, and a state store that forgets abandoned logins.

use crate::config::{Config, METADATA_PATH};
use anyhow::{Context, Result};
use atrium_api::did_doc::DidDocument;
use atrium_api::types::string::{AtIdentifier, Did, Handle};
use atrium_common::resolver::Resolver;
use atrium_common::store::Store;
use atrium_identity::did::{CommonDidResolver, CommonDidResolverConfig};
use atrium_identity::handle::{AtprotoHandleResolver, AtprotoHandleResolverConfig, DnsTxtResolver};
use atrium_oauth::store::session::MemorySessionStore;
use atrium_oauth::store::state::{InternalStateData, StateStore};
use atrium_oauth::{
    AtprotoClientMetadata, AtprotoLocalhostClientMetadata, AuthMethod, GrantType, KnownScope,
    OAuthClient, OAuthClientConfig, OAuthClientMetadata, OAuthResolverConfig, Scope,
};
use atrium_xrpc::HttpClient;
use hickory_resolver::TokioAsyncResolver;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// `atrium_xrpc::HttpClient` over the workspace's rustls reqwest.
#[derive(Clone)]
pub struct RustlsHttpClient {
    client: reqwest::Client,
}

impl RustlsHttpClient {
    /// Trusts the public roots plus whatever `SOCK_CA_BUNDLE` (or `FOJO_CA_BUNDLE`) names.
    pub fn new() -> Result<Self> {
        let builder = reqwest::Client::builder()
            .user_agent(concat!("sock-auth/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20));
        let client = sockcore::http::with_env_ca_bundle(builder)?.build()?;
        Ok(Self { client })
    }
}

impl HttpClient for RustlsHttpClient {
    async fn send_http(
        &self,
        request: atrium_xrpc::http::Request<Vec<u8>>,
    ) -> core::result::Result<
        atrium_xrpc::http::Response<Vec<u8>>,
        Box<dyn std::error::Error + Send + Sync + 'static>,
    > {
        let response = self.client.execute(request.try_into()?).await?;
        let mut builder = atrium_xrpc::http::Response::builder().status(response.status());
        for (k, v) in response.headers() {
            builder = builder.header(k, v);
        }
        Ok(builder.body(response.bytes().await?.to_vec())?)
    }
}

/// `_atproto.<handle>` TXT lookups through the system resolver.
pub struct SystemDnsTxt {
    resolver: TokioAsyncResolver,
}

impl SystemDnsTxt {
    pub fn new() -> Result<Self> {
        Ok(Self {
            resolver: TokioAsyncResolver::tokio_from_system_conf().context("system DNS config")?,
        })
    }
}

impl DnsTxtResolver for SystemDnsTxt {
    async fn resolve(
        &self,
        query: &str,
    ) -> core::result::Result<Vec<String>, Box<dyn std::error::Error + Send + Sync + 'static>> {
        Ok(self
            .resolver
            .txt_lookup(query)
            .await?
            .iter()
            .map(|txt| txt.to_string())
            .collect())
    }
}

/// atrium's `MemoryStateStore` never forgets. A login the player walks away
/// from would sit there for the life of the process, so this one expires.
#[derive(Clone)]
pub struct ExpiringStateStore {
    inner: Arc<Mutex<HashMap<String, (Instant, InternalStateData)>>>,
    ttl: Duration,
}

impl ExpiringStateStore {
    pub fn new(ttl: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
            ttl,
        }
    }
}

impl Store<String, InternalStateData> for ExpiringStateStore {
    type Error = Infallible;

    async fn get(
        &self,
        key: &String,
    ) -> core::result::Result<Option<InternalStateData>, Infallible> {
        let map = self.inner.lock().await;
        Ok(map
            .get(key)
            .filter(|(t, _)| t.elapsed() < self.ttl)
            .map(|(_, v)| v.clone()))
    }
    async fn set(
        &self,
        key: String,
        value: InternalStateData,
    ) -> core::result::Result<(), Infallible> {
        let mut map = self.inner.lock().await;
        map.retain(|_, (t, _)| t.elapsed() < self.ttl);
        map.insert(key, (Instant::now(), value));
        Ok(())
    }
    async fn del(&self, key: &String) -> core::result::Result<(), Infallible> {
        self.inner.lock().await.remove(key);
        Ok(())
    }
    async fn clear(&self) -> core::result::Result<(), Infallible> {
        self.inner.lock().await.clear();
        Ok(())
    }
}

impl StateStore for ExpiringStateStore {}

pub type DidRes = CommonDidResolver<RustlsHttpClient>;
pub type HandleRes = AtprotoHandleResolver<SystemDnsTxt, RustlsHttpClient>;
pub type Client =
    OAuthClient<ExpiringStateStore, MemorySessionStore, DidRes, HandleRes, RustlsHttpClient>;

/// Everything the HTTP handlers need to run and then double-check a login.
pub struct Oauth {
    pub client: Client,
    /// Handle on the client's session store, so the tokens atrium parks
    /// there can be thrown away the moment the DID is known.
    pub sessions: MemorySessionStore,
    /// Our own resolvers (atrium's are private) for the post-callback check.
    pub did_resolver: DidRes,
    pub handle_resolver: HandleRes,
}

pub fn did_resolver(cfg: &Config, http: &RustlsHttpClient) -> DidRes {
    CommonDidResolver::new(CommonDidResolverConfig {
        plc_directory_url: cfg.plc_url.clone(),
        http_client: Arc::new(http.clone()),
    })
}

pub fn handle_resolver(http: &RustlsHttpClient) -> Result<HandleRes> {
    Ok(AtprotoHandleResolver::new(AtprotoHandleResolverConfig {
        dns_txt_resolver: SystemDnsTxt::new()?,
        http_client: Arc::new(http.clone()),
    }))
}

pub fn build(cfg: &Config) -> Result<Oauth> {
    let http = RustlsHttpClient::new()?;
    let sessions = MemorySessionStore::default();
    let redirect_uri = cfg.redirect_uri()?;
    let resolver = OAuthResolverConfig {
        did_resolver: did_resolver(cfg, &http),
        handle_resolver: handle_resolver(&http)?,
        authorization_server_metadata: Default::default(),
        protected_resource_metadata: Default::default(),
    };
    // atrium's two metadata flavours are different types, so the config is
    // built twice rather than once with a branch inside it.
    let client = if cfg.dev_mode() {
        OAuthClient::new(OAuthClientConfig {
            client_metadata: AtprotoLocalhostClientMetadata {
                redirect_uris: Some(vec![redirect_uri]),
                scopes: Some(vec![Scope::Known(KnownScope::Atproto)]),
            },
            keys: None,
            state_store: ExpiringStateStore::new(Duration::from_secs(600)),
            session_store: sessions.clone(),
            resolver,
            http_client: http.clone(),
        })
    } else {
        OAuthClient::new(OAuthClientConfig {
            client_metadata: AtprotoClientMetadata {
                client_id: cfg.metadata_url(),
                client_uri: Some(cfg.public_url().to_string()),
                redirect_uris: vec![redirect_uri],
                token_endpoint_auth_method: AuthMethod::None,
                grant_types: vec![GrantType::AuthorizationCode, GrantType::RefreshToken],
                scopes: vec![Scope::Known(KnownScope::Atproto)],
                jwks_uri: None,
                token_endpoint_auth_signing_alg: None,
            },
            keys: None,
            state_store: ExpiringStateStore::new(Duration::from_secs(600)),
            session_store: sessions.clone(),
            resolver,
            http_client: http.clone(),
        })
    }
    .context("building atproto OAuth client")?;
    Ok(Oauth {
        client,
        sessions,
        did_resolver: did_resolver(cfg, &http),
        handle_resolver: handle_resolver(&http)?,
    })
}

/// The client metadata document served at `/oauth-client-metadata.json`.
/// In production its URL *is* the `client_id`; the authorization server
/// fetches it during PAR. `client_id` and `redirect_uris` come from the live
/// atrium client so what we publish matches what we send.
pub fn metadata_doc(cfg: &Config, m: &OAuthClientMetadata) -> Value {
    let mut doc = json!({
        "client_id": m.client_id,
        "client_name": cfg.client_name,
        "redirect_uris": m.redirect_uris,
        "scope": "atproto",
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "application_type": if cfg.dev_mode() { "native" } else { "web" },
        "token_endpoint_auth_method": "none",
        "dpop_bound_access_tokens": true,
    });
    if !cfg.dev_mode() {
        // Must share a hostname with client_id; it does, by construction.
        doc["client_uri"] = Value::String(cfg.public_url().to_string());
    }
    debug_assert!(cfg.dev_mode() || m.client_id.ends_with(METADATA_PATH));
    doc
}

/// What the player typed at `/login`.
pub enum LoginInput {
    Handle(Handle),
    Did(Did),
    /// A PDS or entryway URL, for when a handle will not resolve. No
    /// identity is expected up front; the one that comes back is taken.
    Service(String),
}

impl LoginInput {
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim().trim_start_matches('@');
        if s.starts_with("https://") {
            return Ok(Self::Service(s.to_string()));
        }
        match s
            .parse::<AtIdentifier>()
            .map_err(|e| anyhow::anyhow!("{e}"))?
        {
            AtIdentifier::Handle(h) => Ok(Self::Handle(h)),
            AtIdentifier::Did(d) => Ok(Self::Did(d)),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            Self::Handle(h) => h.as_str(),
            Self::Did(d) => d.as_str(),
            Self::Service(s) => s,
        }
    }
}

/// The spec: when the flow started from an account identifier the `sub`
/// that comes back MUST be that account. atrium verifies the issuer binding
/// but not this, so it is done here. Returns the display handle, if one
/// could be established bidirectionally.
pub async fn confirm_identity(o: &Oauth, input: &LoginInput, sub: &Did) -> Result<Option<String>> {
    let doc: DidDocument = o
        .did_resolver
        .resolve(sub)
        .await
        .context("resolving the signed-in DID")?;
    let doc_handle = doc
        .also_known_as
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find_map(|aka| aka.strip_prefix("at://"))
        .map(str::to_string);
    match input {
        LoginInput::Did(expected) => {
            anyhow::ensure!(
                expected == sub,
                "signed in as {} but login was for {}",
                sub.as_str(),
                expected.as_str()
            );
        }
        LoginInput::Handle(expected) => {
            let resolved = o
                .handle_resolver
                .resolve(expected)
                .await
                .context("resolving the login handle")?;
            anyhow::ensure!(
                &resolved == sub,
                "signed in as {} but handle {} resolves to {}",
                sub.as_str(),
                expected.as_str(),
                resolved.as_str()
            );
            // The handle the player typed is the DID's; prefer it over the
            // doc's spelling only if the doc agrees.
            if doc_handle.as_deref() == Some(expected.as_str()) {
                return Ok(Some(expected.as_str().to_string()));
            }
        }
        LoginInput::Service(_) => {}
    }
    // Display handle: check it points back at the DID; drop it if not.
    let Some(h) = doc_handle else { return Ok(None) };
    let Ok(handle) = h.parse::<Handle>() else {
        return Ok(None);
    };
    match o.handle_resolver.resolve(&handle).await {
        Ok(d) if &d == sub => Ok(Some(h)),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prod_cfg() -> Config {
        let mut c = Config {
            public_url: Some("https://auth.example.org".into()),
            ..Default::default()
        };
        c.validate().unwrap();
        c
    }

    #[tokio::test]
    async fn metadata_doc_shape_prod() {
        let cfg = prod_cfg();
        let o = build(&cfg).unwrap();
        let doc = metadata_doc(&cfg, &o.client.client_metadata);
        assert_eq!(
            doc["client_id"],
            "https://auth.example.org/oauth-client-metadata.json"
        );
        assert_eq!(doc["client_uri"], "https://auth.example.org");
        assert_eq!(doc["client_name"], "Friends of Joanna");
        assert_eq!(
            doc["redirect_uris"],
            json!(["https://auth.example.org/callback"])
        );
        assert_eq!(doc["scope"], "atproto");
        assert_eq!(
            doc["grant_types"],
            json!(["authorization_code", "refresh_token"])
        );
        assert_eq!(doc["response_types"], json!(["code"]));
        assert_eq!(doc["application_type"], "web");
        assert_eq!(doc["token_endpoint_auth_method"], "none");
        assert_eq!(doc["dpop_bound_access_tokens"], true);
        assert!(doc.get("jwks").is_none() && doc.get("jwks_uri").is_none());
    }

    #[tokio::test]
    async fn metadata_doc_shape_dev() {
        let mut cfg = Config::default();
        cfg.validate().unwrap();
        let o = build(&cfg).unwrap();
        let doc = metadata_doc(&cfg, &o.client.client_metadata);
        let id = doc["client_id"].as_str().unwrap();
        assert!(id.starts_with("http://localhost?"), "{id}");
        assert!(
            id.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8787%2Fcallback"),
            "{id}"
        );
        assert!(id.contains("scope=atproto"), "{id}");
        assert_eq!(
            doc["redirect_uris"],
            json!(["http://127.0.0.1:8787/callback"])
        );
        assert_eq!(doc["application_type"], "native");
        assert!(doc.get("client_uri").is_none());
    }

    #[test]
    fn login_input_parsing() {
        assert!(matches!(
            LoginInput::parse("@someone.bsky.social").unwrap(),
            LoginInput::Handle(_)
        ));
        assert!(matches!(
            LoginInput::parse("did:plc:abcdefghijklmnopqrstuvwx").unwrap(),
            LoginInput::Did(_)
        ));
        assert!(matches!(
            LoginInput::parse("https://bsky.social").unwrap(),
            LoginInput::Service(_)
        ));
        assert!(LoginInput::parse("not a handle").is_err());
    }

    #[tokio::test]
    async fn state_store_expires() {
        let s = ExpiringStateStore::new(Duration::from_millis(0));
        let data = InternalStateData {
            iss: "x".into(),
            dpop_key: serde_json::from_value(json!({"kty":"oct","k":"AAAA"})).unwrap(),
            verifier: "v".into(),
            app_state: None,
        };
        s.set("k".into(), data).await.unwrap();
        assert!(s.get(&"k".to_string()).await.unwrap().is_none());
    }
}
