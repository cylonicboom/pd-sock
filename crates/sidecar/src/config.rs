//! Configuration: a TOML file, with every key overridable from the
//! environment (`SIDECAR_*`) or the command line.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{bail, Context};
use serde::Deserialize;

pub const DEFAULT_POLL_SECS: u64 = 60;

/// Whether join events get verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Verify {
    /// Never answer joins; pd decides on its own.
    #[default]
    Off,
    /// Every join must carry a ticket that verifies against `auth_pubkey`.
    Required,
}

impl FromStr for Verify {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(Verify::Off),
            "required" => Ok(Verify::Required),
            other => Err(format!(
                "verify must be \"off\" or \"required\", not {other:?}"
            )),
        }
    }
}

impl std::fmt::Display for Verify {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Verify::Off => "off",
            Verify::Required => "required",
        })
    }
}

/// The resolved configuration the loops run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// This instance's name in servers.json.
    pub instance: String,
    /// `https://…/servers.json` or a local path.
    pub servers_url: String,
    /// `Captain.StandingFile` in pd.ini; the sidecar owns it.
    pub standing_file: PathBuf,
    /// Directory pd writes `pd.log` into.
    pub log_dir: PathBuf,
    /// pd's `api.json`. Without it there is no intercom.
    pub api_json: Option<PathBuf>,
    /// auth's public key PEM, for ticket verification.
    pub auth_pubkey: Option<PathBuf>,
    /// Device keys whose passes are no longer honoured, one per line
    /// (`sockcore::pass::Revoked`). Read at each join. Not set: nothing
    /// is revoked.
    pub revoked_file: Option<PathBuf>,
    /// Where to write status.json.
    pub status_file: PathBuf,
    /// How often to refresh servers.json.
    pub poll_secs: u64,
    pub verify: Verify,
    /// Where the build record goes (`record::Writer`). `None`: not written.
    pub record: Option<crate::record::Writer>,
}

/// The TOML file as written: every key optional so overrides can fill
/// the gaps, and so a missing required key is reported by name.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RawConfig {
    pub instance: Option<String>,
    pub servers_url: Option<String>,
    pub standing_file: Option<PathBuf>,
    pub log_dir: Option<PathBuf>,
    pub api_json: Option<PathBuf>,
    pub auth_pubkey: Option<PathBuf>,
    pub revoked_file: Option<PathBuf>,
    pub status_file: Option<PathBuf>,
    pub poll_secs: Option<u64>,
    pub verify: Option<Verify>,
    pub pds_url: Option<String>,
    pub record_handle: Option<String>,
    pub record_password_file: Option<PathBuf>,
}

/// Command-line / environment overrides. Same keys as the file.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct Overrides {
    /// Instance name in servers.json.
    #[arg(long, env = "SIDECAR_INSTANCE")]
    pub instance: Option<String>,
    /// HTTPS URL or local path of servers.json.
    #[arg(long, env = "SIDECAR_SERVERS_URL")]
    pub servers_url: Option<String>,
    /// Standing file pd reads (Captain.StandingFile).
    #[arg(long, env = "SIDECAR_STANDING_FILE")]
    pub standing_file: Option<PathBuf>,
    /// Directory pd writes pd.log into.
    #[arg(long, env = "SIDECAR_LOG_DIR")]
    pub log_dir: Option<PathBuf>,
    /// pd's api.json (optional; no intercom without it).
    #[arg(long, env = "SIDECAR_API_JSON")]
    pub api_json: Option<PathBuf>,
    /// auth's public key PEM (optional; needed for verify=required).
    #[arg(long, env = "SIDECAR_AUTH_PUBKEY")]
    pub auth_pubkey: Option<PathBuf>,
    /// Revoked device keys, one per line (optional; read at each join).
    #[arg(long, env = "SIDECAR_REVOKED_FILE")]
    pub revoked_file: Option<PathBuf>,
    /// Where to write status.json.
    #[arg(long, env = "SIDECAR_STATUS_FILE")]
    pub status_file: Option<PathBuf>,
    /// servers.json refresh interval in seconds.
    #[arg(long, env = "SIDECAR_POLL_SECS")]
    pub poll_secs: Option<u64>,
    /// "off" or "required".
    #[arg(long, env = "SIDECAR_VERIFY")]
    pub verify: Option<Verify>,
    /// The operator's PDS, for the build record. With record_handle and
    /// record_password_file; all three or none.
    #[arg(long, env = "SIDECAR_PDS_URL")]
    pub pds_url: Option<String>,
    /// The operator's handle or DID, to sign in as.
    #[arg(long, env = "SIDECAR_RECORD_HANDLE")]
    pub record_handle: Option<String>,
    /// A file holding the operator's app password (e.g. /run/secrets/…).
    #[arg(long, env = "SIDECAR_RECORD_PASSWORD_FILE")]
    pub record_password_file: Option<PathBuf>,
}

impl RawConfig {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        Ok(toml::from_str(text)?)
    }

    /// Overrides win over the file.
    pub fn apply(mut self, o: &Overrides) -> Self {
        if o.instance.is_some() {
            self.instance.clone_from(&o.instance);
        }
        if o.servers_url.is_some() {
            self.servers_url.clone_from(&o.servers_url);
        }
        if o.standing_file.is_some() {
            self.standing_file.clone_from(&o.standing_file);
        }
        if o.log_dir.is_some() {
            self.log_dir.clone_from(&o.log_dir);
        }
        if o.api_json.is_some() {
            self.api_json.clone_from(&o.api_json);
        }
        if o.auth_pubkey.is_some() {
            self.auth_pubkey.clone_from(&o.auth_pubkey);
        }
        if o.revoked_file.is_some() {
            self.revoked_file.clone_from(&o.revoked_file);
        }
        if o.status_file.is_some() {
            self.status_file.clone_from(&o.status_file);
        }
        if o.poll_secs.is_some() {
            self.poll_secs = o.poll_secs;
        }
        if o.verify.is_some() {
            self.verify = o.verify;
        }
        if o.pds_url.is_some() {
            self.pds_url.clone_from(&o.pds_url);
        }
        if o.record_handle.is_some() {
            self.record_handle.clone_from(&o.record_handle);
        }
        if o.record_password_file.is_some() {
            self.record_password_file
                .clone_from(&o.record_password_file);
        }
        self
    }

    pub fn finish(self) -> anyhow::Result<Config> {
        fn need<T>(v: Option<T>, key: &str) -> anyhow::Result<T> {
            v.with_context(|| {
                format!(
                    "config: `{key}` is required (file key or SIDECAR_{})",
                    key.to_ascii_uppercase()
                )
            })
        }
        let record = match (self.pds_url, self.record_handle, self.record_password_file) {
            (None, None, None) => None,
            (Some(pds_url), Some(handle), Some(password_file)) => {
                if !source_is_url(&pds_url) {
                    bail!("config: `pds_url` must be an http(s) address, not {pds_url:?}");
                }
                if handle.trim().is_empty() {
                    bail!("config: `record_handle` is empty");
                }
                Some(crate::record::Writer {
                    pds_url,
                    handle,
                    password_file,
                })
            }
            (u, h, p) => {
                let missing: Vec<&str> = [
                    (u.is_none(), "pds_url"),
                    (h.is_none(), "record_handle"),
                    (p.is_none(), "record_password_file"),
                ]
                .into_iter()
                .filter_map(|(m, k)| m.then_some(k))
                .collect();
                bail!(
                    "config: the build record needs pds_url, record_handle and record_password_file together; missing {}",
                    missing.join(", ")
                );
            }
        };
        let cfg = Config {
            instance: need(self.instance, "instance")?,
            servers_url: need(self.servers_url, "servers_url")?,
            standing_file: need(self.standing_file, "standing_file")?,
            log_dir: need(self.log_dir, "log_dir")?,
            api_json: self.api_json,
            auth_pubkey: self.auth_pubkey,
            revoked_file: self.revoked_file,
            status_file: need(self.status_file, "status_file")?,
            poll_secs: self.poll_secs.unwrap_or(DEFAULT_POLL_SECS),
            verify: self.verify.unwrap_or_default(),
            record,
        };
        if cfg.instance.trim().is_empty() {
            bail!("config: `instance` is empty");
        }
        if cfg.poll_secs == 0 {
            bail!("config: `poll_secs` must be at least 1");
        }
        if cfg.verify == Verify::Required && cfg.auth_pubkey.is_none() {
            bail!("config: verify = \"required\" needs `auth_pubkey`");
        }
        if cfg.record.is_some() && cfg.api_json.is_none() {
            bail!("config: the build record is read from pd's api.json; set `api_json`");
        }
        Ok(cfg)
    }
}

impl Config {
    /// Read the file (a missing file is an empty one, so a fully
    /// env-driven deployment needs no file at all), apply overrides,
    /// and check the result.
    pub fn load(path: &Path, overrides: &Overrides) -> anyhow::Result<Self> {
        let raw = match std::fs::read_to_string(path) {
            Ok(text) => RawConfig::parse(&text)
                .with_context(|| format!("config: parsing {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!("config: {} not found, using overrides only", path.display());
                RawConfig::default()
            }
            Err(e) => return Err(e).with_context(|| format!("config: reading {}", path.display())),
        };
        raw.apply(overrides).finish()
    }
}

pub fn source_is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
instance = "baeddel"
servers_url = "https://baeddel.institute/servers.json"
standing_file = "/srv/pd/standing.list"
log_dir = "/srv/pd"
api_json = "/srv/pd/api.json"
auth_pubkey = "/srv/pd/auth.pub"
status_file = "/srv/pd/status.json"
poll_secs = 30
verify = "required"
"#;

    #[test]
    fn parses_full_file() {
        let c = RawConfig::parse(FULL).unwrap().finish().unwrap();
        assert_eq!(c.instance, "baeddel");
        assert!(source_is_url(&c.servers_url));
        assert_eq!(c.poll_secs, 30);
        assert_eq!(c.verify, Verify::Required);
        assert_eq!(c.api_json.as_deref(), Some(Path::new("/srv/pd/api.json")));
    }

    #[test]
    fn defaults_fill_in() {
        let c = RawConfig::parse(
            r#"
instance = "a"
servers_url = "./servers.json"
standing_file = "standing.list"
log_dir = "."
status_file = "status.json"
"#,
        )
        .unwrap()
        .finish()
        .unwrap();
        assert_eq!(c.poll_secs, DEFAULT_POLL_SECS);
        assert_eq!(c.verify, Verify::Off);
        assert!(!source_is_url(&c.servers_url));
        assert!(c.api_json.is_none());
        assert!(c.auth_pubkey.is_none());
    }

    #[test]
    fn missing_required_key_is_named() {
        let err = RawConfig::parse("instance = \"a\"\n")
            .unwrap()
            .finish()
            .unwrap_err();
        assert!(err.to_string().contains("`servers_url`"), "{err}");
    }

    #[test]
    fn unknown_key_is_refused() {
        assert!(RawConfig::parse("instnace = \"a\"\n").is_err());
    }

    #[test]
    fn required_verify_needs_pubkey() {
        let text = FULL.replace("auth_pubkey = \"/srv/pd/auth.pub\"\n", "");
        let err = RawConfig::parse(&text).unwrap().finish().unwrap_err();
        assert!(err.to_string().contains("auth_pubkey"), "{err}");
    }

    #[test]
    fn overrides_win() {
        let o = Overrides {
            instance: Some("other".into()),
            poll_secs: Some(5),
            verify: Some(Verify::Off),
            ..Default::default()
        };
        let c = RawConfig::parse(FULL).unwrap().apply(&o).finish().unwrap();
        assert_eq!(c.instance, "other");
        assert_eq!(c.poll_secs, 5);
        assert_eq!(c.verify, Verify::Off);
        assert_eq!(c.servers_url, "https://baeddel.institute/servers.json");
    }

    #[test]
    fn the_build_record_is_off_by_default() {
        let c = RawConfig::parse(FULL).unwrap().finish().unwrap();
        assert!(c.record.is_none());
    }

    #[test]
    fn the_build_record_takes_all_three() {
        let text = format!(
            "{FULL}pds_url = \"https://pds.example\"\nrecord_handle = \"ops.example\"\nrecord_password_file = \"/run/secrets/pds\"\n"
        );
        let c = RawConfig::parse(&text).unwrap().finish().unwrap();
        let w = c.record.unwrap();
        assert_eq!(w.pds_url, "https://pds.example");
        assert_eq!(w.handle, "ops.example");
        assert_eq!(w.password_file, Path::new("/run/secrets/pds"));
    }

    #[test]
    fn the_build_record_names_what_is_missing() {
        let text = format!("{FULL}pds_url = \"https://pds.example\"\n");
        let err = RawConfig::parse(&text).unwrap().finish().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("record_handle") && msg.contains("record_password_file"),
            "{msg}"
        );
    }

    #[test]
    fn the_build_record_needs_api_json_and_a_url() {
        let both = "pds_url = \"https://pds.example\"\nrecord_handle = \"ops\"\nrecord_password_file = \"pw\"\n";
        let no_api = format!(
            "{}{both}",
            FULL.replace("api_json = \"/srv/pd/api.json\"\n", "")
        );
        let err = RawConfig::parse(&no_api).unwrap().finish().unwrap_err();
        assert!(err.to_string().contains("api_json"), "{err}");
        let bad = format!(
            "{FULL}{}",
            both.replace("https://pds.example", "pds.example")
        );
        assert!(RawConfig::parse(&bad).unwrap().finish().is_err());
    }

    #[test]
    fn verify_parses_from_str() {
        assert_eq!("off".parse::<Verify>().unwrap(), Verify::Off);
        assert_eq!("Required".parse::<Verify>().unwrap(), Verify::Required);
        assert!("maybe".parse::<Verify>().is_err());
    }

    #[test]
    fn load_missing_file_uses_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let o = Overrides {
            instance: Some("a".into()),
            servers_url: Some("s.json".into()),
            standing_file: Some("st".into()),
            log_dir: Some(".".into()),
            status_file: Some("status.json".into()),
            ..Default::default()
        };
        let c = Config::load(&dir.path().join("nope.toml"), &o).unwrap();
        assert_eq!(c.instance, "a");
    }
}
