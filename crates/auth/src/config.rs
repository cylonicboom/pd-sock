//! Operator configuration: a small TOML file, every key overridable from
//! the environment (`AUTH_LISTEN`, `AUTH_PUBLIC_URL`, `AUTH_SIGNING_KEY`,
//! `AUTH_TICKET_TTL_SECS`, `AUTH_PASS_TTL_DAYS`, `AUTH_CLIENT_NAME`,
//! `AUTH_PLC_URL`, `AUTH_TICKET_PREFIX`, `AUTH_PASS_PREFIX`,
//! `AUTH_PASS_PROOF_TAG`). Extra trust
//! roots come from `SOCK_CA_BUNDLE` (or `FOJO_CA_BUNDLE`), shared with every other service.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sockcore::Wire;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use url::Url;

pub const METADATA_PATH: &str = "/oauth-client-metadata.json";
pub const CALLBACK_PATH: &str = "/callback";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Socket the HTTP service binds.
    pub listen: String,
    /// Base URL the service is reachable at from the public internet, no
    /// trailing slash. `https://…` in production. `http://localhost:<port>`
    /// selects the atproto loopback dev client.
    pub public_url: Option<String>,
    /// ed25519 PKCS#8 PEM. Created (mode 0600) on first run if missing.
    pub signing_key: PathBuf,
    /// How long an issued ticket stays valid.
    pub ticket_ttl_secs: u64,
    /// How long a pass stays valid (`sockcore::pass`): a sign-in bound to
    /// a key on the player's machine, so it can last where a ticket cannot.
    /// 0 issues no passes.
    pub pass_ttl_days: u64,
    /// Shown to the player on the authorization server's consent page.
    pub client_name: String,
    /// The did:plc directory DIDs are resolved against. The public one
    /// unless this auth serves a LAN stack (`lan/` in this repo).
    pub plc_url: String,
    /// What this deployment writes on its tickets and passes
    /// (`sockcore::wire`). Wire format: whatever checks them has to agree,
    /// and changing them breaks every pass already issued. fojo's unless
    /// set.
    pub ticket_prefix: String,
    pub pass_prefix: String,
    pub pass_proof_tag: String,
    /// The three above, checked. Filled by `validate`.
    #[serde(skip)]
    pub(crate) wire: Wire,
}

pub const DEFAULT_PLC_URL: &str = "https://plc.directory";

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8787".into(),
            public_url: None,
            signing_key: PathBuf::from("auth.key"),
            ticket_ttl_secs: 600,
            pass_ttl_days: 30,
            client_name: "Friends of Joanna".into(),
            plc_url: DEFAULT_PLC_URL.into(),
            ticket_prefix: Wire::FOJO.ticket().into(),
            pass_prefix: Wire::FOJO.pass().into(),
            pass_proof_tag: Wire::FOJO.proof_tag().into(),
            wire: Wire::FOJO,
        }
    }
}

impl Config {
    /// Load `path` if it exists (a missing file means "all defaults"), then
    /// apply environment overrides.
    pub fn load(path: &Path) -> Result<Self> {
        let mut cfg = if path.exists() {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?
        } else {
            tracing::info!(path = %path.display(), "no config file; using defaults");
            Self::default()
        };
        cfg.apply_env(|k| std::env::var(k).ok());
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) {
        if let Some(v) = get("AUTH_LISTEN") {
            self.listen = v;
        }
        if let Some(v) = get("AUTH_PUBLIC_URL") {
            self.public_url = Some(v);
        }
        if let Some(v) = get("AUTH_SIGNING_KEY") {
            self.signing_key = PathBuf::from(v);
        }
        if let Some(v) = get("AUTH_TICKET_TTL_SECS") {
            if let Ok(n) = v.parse() {
                self.ticket_ttl_secs = n;
            }
        }
        if let Some(v) = get("AUTH_PASS_TTL_DAYS") {
            if let Ok(n) = v.parse() {
                self.pass_ttl_days = n;
            }
        }
        if let Some(v) = get("AUTH_CLIENT_NAME") {
            self.client_name = v;
        }
        if let Some(v) = get("AUTH_PLC_URL") {
            self.plc_url = v;
        }
        if let Some(v) = get("AUTH_TICKET_PREFIX") {
            self.ticket_prefix = v;
        }
        if let Some(v) = get("AUTH_PASS_PREFIX") {
            self.pass_prefix = v;
        }
        if let Some(v) = get("AUTH_PASS_PROOF_TAG") {
            self.pass_proof_tag = v;
        }
    }

    pub fn validate(&mut self) -> Result<()> {
        let listen = self.listen_addr()?;
        if self.public_url.is_none() {
            let dev = format!("http://localhost:{}", listen.port());
            tracing::warn!(public_url = %dev, "public_url not set; assuming the loopback dev client");
            self.public_url = Some(dev);
        }
        let url = self.public_url_parsed()?;
        match url.scheme() {
            "https" => {}
            "http" => {
                let host = url.host_str().unwrap_or("");
                if host != "localhost" && host != "127.0.0.1" && host != "[::1]" {
                    bail!(
                        "public_url {url} is http:// but not loopback; production needs https://"
                    );
                }
            }
            s => bail!("public_url scheme {s:?} is not http or https"),
        }
        if url.path() != "/" || url.query().is_some() {
            bail!(
                "public_url must be a bare origin like https://auth.example.org (no path or query)"
            );
        }
        self.wire = Wire::new(
            &*self.ticket_prefix,
            &*self.pass_prefix,
            &*self.pass_proof_tag,
        )
        .context("ticket_prefix / pass_prefix / pass_proof_tag")?;
        if self.ticket_ttl_secs == 0 {
            bail!("ticket_ttl_secs must be > 0");
        }
        if self.pass_ttl_days > 366 {
            bail!("pass_ttl_days must be at most 366");
        }
        let plc = Url::parse(&self.plc_url)
            .with_context(|| format!("plc_url {:?} is not a URL", self.plc_url))?;
        if plc.scheme() != "https" && plc.scheme() != "http" {
            bail!("plc_url must be http(s)");
        }
        while self.plc_url.ends_with('/') {
            self.plc_url.pop();
        }
        // Normalise: no trailing slash.
        let s = self.public_url.as_mut().expect("set above");
        while s.ends_with('/') {
            s.pop();
        }
        Ok(())
    }

    pub fn listen_addr(&self) -> Result<SocketAddr> {
        self.listen
            .parse()
            .with_context(|| format!("listen {:?} is not host:port", self.listen))
    }

    pub fn public_url(&self) -> &str {
        self.public_url.as_deref().expect("validated")
    }

    pub fn public_url_parsed(&self) -> Result<Url> {
        Url::parse(self.public_url())
            .with_context(|| format!("public_url {:?} is not a URL", self.public_url()))
    }

    /// `http://` public_url means the atproto loopback development client.
    pub fn dev_mode(&self) -> bool {
        self.public_url().starts_with("http://")
    }

    pub fn metadata_url(&self) -> String {
        format!("{}{METADATA_PATH}", self.public_url())
    }

    /// Where the authorization server sends the browser back. In dev mode
    /// the spec requires a loopback IP literal, never `localhost`.
    pub fn redirect_uri(&self) -> Result<String> {
        if self.dev_mode() {
            let url = self.public_url_parsed()?;
            let port = url.port_or_known_default().unwrap_or(80);
            Ok(format!("http://127.0.0.1:{port}{CALLBACK_PATH}"))
        } else {
            Ok(format!("{}{CALLBACK_PATH}", self.public_url()))
        }
    }

    /// The prefixes tickets and passes are written with.
    pub fn wire(&self) -> &Wire {
        &self.wire
    }

    pub fn ticket_ttl(&self) -> chrono::Duration {
        chrono::Duration::seconds(self.ticket_ttl_secs as i64)
    }

    /// `None` when passes are turned off.
    pub fn pass_ttl(&self) -> Option<chrono::Duration> {
        (self.pass_ttl_days > 0).then(|| chrono::Duration::days(self.pass_ttl_days as i64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_dev_loopback() {
        let mut c = Config::default();
        c.validate().unwrap();
        assert!(c.dev_mode());
        assert_eq!(c.public_url(), "http://localhost:8787");
        assert_eq!(c.plc_url, DEFAULT_PLC_URL);
        assert_eq!(c.redirect_uri().unwrap(), "http://127.0.0.1:8787/callback");
    }

    #[test]
    fn prod_urls_and_env_override() {
        let mut c = Config::default();
        c.apply_env(|k| match k {
            "AUTH_PUBLIC_URL" => Some("https://auth.example.org/".into()),
            "AUTH_TICKET_TTL_SECS" => Some("42".into()),
            "AUTH_PASS_TTL_DAYS" => Some("7".into()),
            "AUTH_PLC_URL" => Some("https://plc.fojo.lan/".into()),
            _ => None,
        });
        c.validate().unwrap();
        assert!(!c.dev_mode());
        assert_eq!(c.ticket_ttl_secs, 42);
        assert_eq!(c.pass_ttl(), Some(chrono::Duration::days(7)));
        assert_eq!(c.plc_url, "https://plc.fojo.lan");
        assert_eq!(
            c.metadata_url(),
            "https://auth.example.org/oauth-client-metadata.json"
        );
        assert_eq!(
            c.redirect_uri().unwrap(),
            "https://auth.example.org/callback"
        );
    }

    #[test]
    fn rejects_plain_http_off_loopback() {
        let mut c = Config {
            public_url: Some("http://auth.example.org".into()),
            ..Default::default()
        };
        assert!(c.validate().is_err());
    }

    #[test]
    fn parses_example_toml() {
        let text = include_str!("../auth.example.toml");
        let mut c: Config = toml::from_str(text).unwrap();
        c.validate().unwrap();
        assert!(!c.dev_mode());
    }
}
